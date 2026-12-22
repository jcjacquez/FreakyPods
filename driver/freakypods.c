/*
 * FreakyPods L2CAP bridge driver.
 *
 * Windows gives applications no L2CAP API, so this driver carries raw bytes
 * between the FreakyPods app and the AirPods' AAP channel (PSM 0x1001). It
 * knows nothing about the protocol itself; that lives in crates/core/src/aap.rs.
 *
 *   CreateFile   opens the channel (one handle per AirPods at a time)
 *   ReadFile     receives a packet
 *   WriteFile    sends one packet
 *   CloseHandle  closes the channel
 *
 * If the AirPods disconnect, the PC sleeps or the device is removed, the
 * channel is closed and pending reads fail. The app then closes its handle and
 * opens a new one when the AirPods are back.
 *
 * Locking:
 *   ChannelLock  passive-level lock around opening and closing the channel.
 *   Transfers    rundown protection; every read/write holds a reference while
 *                it uses ChannelHandle. Only an open channel hands them out.
 */
#include <ntddk.h>
#include <wdf.h>
#include <initguid.h>
#include <bthdef.h>
#include <bthguid.h>
#include <bthioctl.h>
#include <sdpnode.h>
#include <bthddi.h>
#include "public.h"

#define AAP_PSM             0x1001
#define MTU_PREFERRED       1024
#define MTU_MAX_IN          0xFFFF
#define INCOMING_QUEUE      16
#define MAX_WRITE           MTU_PREFERRED
#define OPEN_TIMEOUT_SEC    10

typedef struct _DEVICE_CONTEXT {
    WDFDEVICE Device;
    WDFIOTARGET Target;
    BTH_PROFILE_DRIVER_INTERFACE Bth;
    BTH_ADDR Address;

    WDFWAITLOCK ChannelLock;
    /* All of these are guarded by ChannelLock. */
    BOOLEAN Ready;              /* the device is started and powered */
    BOOLEAN ChannelOpen;
    WDFFILEOBJECT Owner;        /* the one handle allowed to be open */
    BRB Brb;                    /* for open and close, never both at once */

    L2CAP_CHANNEL_HANDLE ChannelHandle;
    ULONG MaxWrite;
    EX_RUNDOWN_REF Transfers;

    volatile LONG RemoteGone;   /* set by the Bluetooth stack's callback */
    WDFWORKITEM DisconnectWork;
} DEVICE_CONTEXT, *PDEVICE_CONTEXT;
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(DEVICE_CONTEXT, DeviceContext)

/* The BRB lives in the request, so it is freed with it and cannot leak. */
typedef struct _TRANSFER_CONTEXT {
    struct _BRB_L2CA_ACL_TRANSFER Brb;
} TRANSFER_CONTEXT, *PTRANSFER_CONTEXT;
WDF_DECLARE_CONTEXT_TYPE_WITH_NAME(TRANSFER_CONTEXT, TransferContext)

DRIVER_INITIALIZE DriverEntry;
static EVT_WDF_DRIVER_DEVICE_ADD EvtDeviceAdd;
static EVT_WDF_DEVICE_SELF_MANAGED_IO_INIT EvtIoInit;
static EVT_WDF_DEVICE_SELF_MANAGED_IO_SUSPEND EvtIoSuspend;
static EVT_WDF_DEVICE_SELF_MANAGED_IO_RESTART EvtIoRestart;
static EVT_WDF_DEVICE_SELF_MANAGED_IO_CLEANUP EvtIoCleanup;
static EVT_WDF_DEVICE_FILE_CREATE EvtFileCreate;
static EVT_WDF_FILE_CLEANUP EvtFileCleanup;
static EVT_WDF_IO_QUEUE_IO_READ EvtRead;
static EVT_WDF_IO_QUEUE_IO_WRITE EvtWrite;
static EVT_WDF_REQUEST_COMPLETION_ROUTINE TransferComplete;
static EVT_WDF_WORKITEM EvtDisconnectWork;

/* ---- channel ---------------------------------------------------------- */

static NTSTATUS
SendBrb(_In_ PDEVICE_CONTEXT Ctx, _In_ size_t Size, _In_ ULONG TimeoutSec)
{
    WDF_MEMORY_DESCRIPTOR mem;
    WDF_REQUEST_SEND_OPTIONS options;

    WDF_MEMORY_DESCRIPTOR_INIT_BUFFER(&mem, &Ctx->Brb, (ULONG)Size);
    WDF_REQUEST_SEND_OPTIONS_INIT(&options, 0);
    if (TimeoutSec != 0) {
        WDF_REQUEST_SEND_OPTIONS_SET_TIMEOUT(&options, WDF_REL_TIMEOUT_IN_SEC(TimeoutSec));
    }
    return WdfIoTargetSendInternalIoctlOthersSynchronously(
        Ctx->Target, NULL, IOCTL_INTERNAL_BTH_SUBMIT_BRB, &mem, NULL, NULL, &options, NULL);
}

/* Called by the Bluetooth stack, possibly at DISPATCH_LEVEL. */
static VOID
IndicationCallback(_In_ PVOID Context, _In_ INDICATION_CODE Indication, _In_ PINDICATION_PARAMETERS Parameters)
{
    PDEVICE_CONTEXT ctx = (PDEVICE_CONTEXT)Context;

    UNREFERENCED_PARAMETER(Parameters);
    if (Indication == IndicationRemoteDisconnect) {
        InterlockedExchange(&ctx->RemoteGone, 1);
        WdfWorkItemEnqueue(ctx->DisconnectWork);
    }
}

/* Caller holds ChannelLock. */
static NTSTATUS
OpenChannel(_In_ PDEVICE_CONTEXT Ctx)
{
    struct _BRB_L2CA_OPEN_CHANNEL *open = &Ctx->Brb.BrbL2caOpenChannel;
    NTSTATUS status;

    RtlZeroMemory(&Ctx->Brb, sizeof(Ctx->Brb));
    Ctx->Bth.BthInitializeBrb(&Ctx->Brb, BRB_L2CA_OPEN_CHANNEL);
    open->BtAddress = Ctx->Address;
    open->Psm = AAP_PSM;
    open->ChannelFlags = CF_ROLE_EITHER | CF_LINK_ENCRYPTED;

    open->ConfigOut.Flags = CFG_MTU;
    open->ConfigOut.Mtu.Min = L2CAP_MIN_MTU;
    open->ConfigOut.Mtu.Preferred = MTU_PREFERRED;
    open->ConfigOut.Mtu.Max = MTU_PREFERRED;

    open->ConfigIn.Flags = CFG_MTU;
    open->ConfigIn.Mtu.Min = L2CAP_MIN_MTU;
    open->ConfigIn.Mtu.Preferred = MTU_PREFERRED;
    open->ConfigIn.Mtu.Max = MTU_MAX_IN;

    open->IncomingQueueDepth = INCOMING_QUEUE;
    open->CallbackFlags = CALLBACK_DISCONNECT;
    open->Callback = IndicationCallback;
    open->CallbackContext = Ctx;
    open->ReferenceObject = WdfDeviceWdmGetDeviceObject(Ctx->Device);

    InterlockedExchange(&Ctx->RemoteGone, 0);
    status = SendBrb(Ctx, sizeof(*open), OPEN_TIMEOUT_SEC);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    if (status != STATUS_SUCCESS) {
        /* e.g. STATUS_TIMEOUT counts as "success" but opened nothing. */
        return STATUS_IO_TIMEOUT;
    }

    Ctx->ChannelHandle = open->ChannelHandle;
    Ctx->ChannelOpen = TRUE;
    ExReInitializeRundownProtection(&Ctx->Transfers);
    /* If the AirPods left meanwhile, DisconnectWork is waiting for our lock. */
    return STATUS_SUCCESS;
}

/* Caller holds ChannelLock. Returns once nothing uses the channel any more. */
static VOID
CloseChannel(_In_ PDEVICE_CONTEXT Ctx)
{
    struct _BRB_L2CA_CLOSE_CHANNEL *close = &Ctx->Brb.BrbL2caCloseChannel;

    if (!Ctx->ChannelOpen) {
        return;
    }

    /* Cancel what was sent; anything racing us now fails to send. */
    WdfIoTargetPurge(Ctx->Target, WdfIoTargetPurgeIoAndWait);
    /* Refuse new transfers and wait for the last one to let go. */
    ExWaitForRundownProtectionRelease(&Ctx->Transfers);
    ExRundownCompleted(&Ctx->Transfers);
    (VOID)WdfIoTargetStart(Ctx->Target);

    RtlZeroMemory(&Ctx->Brb, sizeof(Ctx->Brb));
    Ctx->Bth.BthInitializeBrb(&Ctx->Brb, BRB_L2CA_CLOSE_CHANNEL);
    close->BtAddress = Ctx->Address;
    close->ChannelHandle = Ctx->ChannelHandle;
    /* No timeout: the stack may call back until this completes. */
    (VOID)SendBrb(Ctx, sizeof(*close), 0);

    Ctx->ChannelHandle = NULL;
    Ctx->ChannelOpen = FALSE;
}

/* The AirPods closed the channel; close our end too, which fails the reads. */
static VOID
EvtDisconnectWork(_In_ WDFWORKITEM WorkItem)
{
    PDEVICE_CONTEXT ctx = DeviceContext((WDFDEVICE)WdfWorkItemGetParentObject(WorkItem));

    WdfWaitLockAcquire(ctx->ChannelLock, NULL);
    /* RemoteGone is cleared by OpenChannel, so a newer channel is left alone. */
    if (ctx->RemoteGone) {
        CloseChannel(ctx);
    }
    WdfWaitLockRelease(ctx->ChannelLock);
}

/* ---- handles ---------------------------------------------------------- */

static VOID
EvtFileCreate(_In_ WDFDEVICE Device, _In_ WDFREQUEST Request, _In_ WDFFILEOBJECT FileObject)
{
    PDEVICE_CONTEXT ctx = DeviceContext(Device);
    NTSTATUS status;

    WdfWaitLockAcquire(ctx->ChannelLock, NULL);
    if (!ctx->Ready) {
        status = STATUS_DEVICE_NOT_READY;
    } else if (ctx->Owner != NULL) {
        status = STATUS_SHARING_VIOLATION;
    } else {
        status = OpenChannel(ctx);
        if (NT_SUCCESS(status)) {
            ctx->Owner = FileObject;
        }
    }
    WdfWaitLockRelease(ctx->ChannelLock);
    WdfRequestComplete(Request, status);
}

/* The app's last handle is closed (or the app died). */
static VOID
EvtFileCleanup(_In_ WDFFILEOBJECT FileObject)
{
    PDEVICE_CONTEXT ctx = DeviceContext(WdfFileObjectGetDevice(FileObject));

    WdfWaitLockAcquire(ctx->ChannelLock, NULL);
    if (ctx->Owner == FileObject) {
        CloseChannel(ctx);
        ctx->Owner = NULL;
    }
    WdfWaitLockRelease(ctx->ChannelLock);
}

/* ---- reads and writes ------------------------------------------------- */

static VOID
TransferComplete(
    _In_ WDFREQUEST Request, _In_ WDFIOTARGET Target, _In_ PWDF_REQUEST_COMPLETION_PARAMS Params, _In_ WDFCONTEXT Context)
{
    PDEVICE_CONTEXT ctx = (PDEVICE_CONTEXT)Context;
    NTSTATUS status = Params->IoStatus.Status;
    ULONG_PTR bytes = NT_SUCCESS(status) ? TransferContext(Request)->Brb.BufferSize : 0;

    UNREFERENCED_PARAMETER(Target);
    ExReleaseRundownProtection(&ctx->Transfers);
    WdfRequestCompleteWithInformation(Request, status, bytes);
}

static VOID
Transfer(_In_ WDFQUEUE Queue, _In_ WDFREQUEST Request, _In_ size_t Length, _In_ BOOLEAN Read)
{
    PDEVICE_CONTEXT ctx = DeviceContext(WdfIoQueueGetDevice(Queue));
    struct _BRB_L2CA_ACL_TRANSFER *brb = &TransferContext(Request)->Brb;
    WDF_OBJECT_ATTRIBUTES attributes;
    WDFMEMORY memory;
    PVOID buffer;
    NTSTATUS status;

    if (Length == 0 || Length > (Read ? MTU_MAX_IN : MAX_WRITE)) {
        WdfRequestComplete(Request, STATUS_INVALID_BUFFER_SIZE);
        return;
    }
    status = Read ? WdfRequestRetrieveOutputBuffer(Request, Length, &buffer, NULL)
                  : WdfRequestRetrieveInputBuffer(Request, Length, &buffer, NULL);
    if (!NT_SUCCESS(status)) {
        WdfRequestComplete(Request, status);
        return;
    }
    if (!ExAcquireRundownProtection(&ctx->Transfers)) {
        WdfRequestComplete(Request, STATUS_DEVICE_NOT_CONNECTED);
        return;
    }

    RtlZeroMemory(brb, sizeof(*brb));
    ctx->Bth.BthInitializeBrb((PBRB)brb, BRB_L2CA_ACL_TRANSFER);
    brb->BtAddress = ctx->Address;
    brb->ChannelHandle = ctx->ChannelHandle;
    brb->TransferFlags = Read ? (ACL_TRANSFER_DIRECTION_IN | ACL_SHORT_TRANSFER_OK) : ACL_TRANSFER_DIRECTION_OUT;
    brb->Buffer = buffer;
    brb->BufferSize = (ULONG)Length;

    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = Request;
    status = WdfMemoryCreatePreallocated(&attributes, brb, sizeof(*brb), &memory);
    if (NT_SUCCESS(status)) {
        status = WdfIoTargetFormatRequestForInternalIoctlOthers(
            ctx->Target, Request, IOCTL_INTERNAL_BTH_SUBMIT_BRB, memory, NULL, NULL, NULL, NULL, NULL);
    }
    if (NT_SUCCESS(status)) {
        WdfRequestSetCompletionRoutine(Request, TransferComplete, ctx);
        if (WdfRequestSend(Request, ctx->Target, WDF_NO_SEND_OPTIONS)) {
            return; /* TransferComplete finishes it */
        }
        status = WdfRequestGetStatus(Request);
        if (NT_SUCCESS(status)) {
            status = STATUS_DEVICE_NOT_CONNECTED;
        }
    }
    ExReleaseRundownProtection(&ctx->Transfers);
    WdfRequestComplete(Request, status);
}

static VOID
EvtRead(_In_ WDFQUEUE Queue, _In_ WDFREQUEST Request, _In_ size_t Length)
{
    Transfer(Queue, Request, Length, TRUE);
}

static VOID
EvtWrite(_In_ WDFQUEUE Queue, _In_ WDFREQUEST Request, _In_ size_t Length)
{
    Transfer(Queue, Request, Length, FALSE);
}

/* ---- device ----------------------------------------------------------- */

static VOID
SetReady(_In_ PDEVICE_CONTEXT Ctx, _In_ BOOLEAN Ready)
{
    WdfWaitLockAcquire(Ctx->ChannelLock, NULL);
    Ctx->Ready = Ready;
    if (!Ready) {
        CloseChannel(Ctx);
    }
    WdfWaitLockRelease(Ctx->ChannelLock);
}

static NTSTATUS
EvtIoInit(_In_ WDFDEVICE Device)
{
    PDEVICE_CONTEXT ctx = DeviceContext(Device);
    BTH_DEVICE_INFO info;
    WDF_MEMORY_DESCRIPTOR mem;
    NTSTATUS status;

    status = WdfFdoQueryForInterface(
        Device, &GUID_BTHDDI_PROFILE_DRIVER_INTERFACE, (PINTERFACE)&ctx->Bth, sizeof(ctx->Bth),
        BTHDDI_PROFILE_DRIVER_INTERFACE_VERSION_FOR_QI, NULL);
    if (!NT_SUCCESS(status)) {
        RtlZeroMemory(&ctx->Bth, sizeof(ctx->Bth));
        return status;
    }

    RtlZeroMemory(&info, sizeof(info));
    WDF_MEMORY_DESCRIPTOR_INIT_BUFFER(&mem, &info, sizeof(info));
    status = WdfIoTargetSendInternalIoctlSynchronously(
        ctx->Target, NULL, IOCTL_INTERNAL_BTHENUM_GET_DEVINFO, NULL, &mem, NULL, NULL);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    ctx->Address = info.address;
    SetReady(ctx, TRUE);
    return STATUS_SUCCESS;
}

/* Runs before sleep and before removal, while the stack below still works. */
static NTSTATUS
EvtIoSuspend(_In_ WDFDEVICE Device)
{
    SetReady(DeviceContext(Device), FALSE);
    return STATUS_SUCCESS;
}

static NTSTATUS
EvtIoRestart(_In_ WDFDEVICE Device)
{
    SetReady(DeviceContext(Device), TRUE);
    return STATUS_SUCCESS;
}

static VOID
EvtIoCleanup(_In_ WDFDEVICE Device)
{
    PDEVICE_CONTEXT ctx = DeviceContext(Device);

    if (ctx->Bth.Interface.InterfaceDereference != NULL) {
        ctx->Bth.Interface.InterfaceDereference(ctx->Bth.Interface.Context);
        RtlZeroMemory(&ctx->Bth, sizeof(ctx->Bth));
    }
}

static NTSTATUS
EvtDeviceAdd(_In_ WDFDRIVER Driver, _Inout_ PWDFDEVICE_INIT DeviceInit)
{
    WDF_PNPPOWER_EVENT_CALLBACKS pnp;
    WDF_FILEOBJECT_CONFIG file;
    WDF_OBJECT_ATTRIBUTES attributes;
    WDF_IO_QUEUE_CONFIG queue;
    WDF_WORKITEM_CONFIG work;
    PDEVICE_CONTEXT ctx;
    WDFDEVICE device;
    NTSTATUS status;

    UNREFERENCED_PARAMETER(Driver);

    WDF_PNPPOWER_EVENT_CALLBACKS_INIT(&pnp);
    pnp.EvtDeviceSelfManagedIoInit = EvtIoInit;
    pnp.EvtDeviceSelfManagedIoSuspend = EvtIoSuspend;
    pnp.EvtDeviceSelfManagedIoRestart = EvtIoRestart;
    pnp.EvtDeviceSelfManagedIoCleanup = EvtIoCleanup;
    WdfDeviceInitSetPnpPowerEventCallbacks(DeviceInit, &pnp);

    WDF_FILEOBJECT_CONFIG_INIT(&file, EvtFileCreate, WDF_NO_EVENT_CALLBACK, EvtFileCleanup);
    WdfDeviceInitSetFileObjectConfig(DeviceInit, &file, WDF_NO_OBJECT_ATTRIBUTES);

    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, TRANSFER_CONTEXT);
    WdfDeviceInitSetRequestAttributes(DeviceInit, &attributes);
    /* Buffered: the app cannot change a packet while the stack reads it. */
    WdfDeviceInitSetIoType(DeviceInit, WdfDeviceIoBuffered);

    WDF_OBJECT_ATTRIBUTES_INIT_CONTEXT_TYPE(&attributes, DEVICE_CONTEXT);
    status = WdfDeviceCreate(&DeviceInit, &attributes, &device);
    if (!NT_SUCCESS(status)) {
        return status;
    }
    ctx = DeviceContext(device);
    ctx->Device = device;
    ctx->Target = WdfDeviceGetIoTarget(device);
    /* Start with transfers refused; only OpenChannel allows them. */
    ExInitializeRundownProtection(&ctx->Transfers);
    ExWaitForRundownProtectionRelease(&ctx->Transfers);
    ExRundownCompleted(&ctx->Transfers);

    WDF_OBJECT_ATTRIBUTES_INIT(&attributes);
    attributes.ParentObject = device;
    status = WdfWaitLockCreate(&attributes, &ctx->ChannelLock);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    WDF_WORKITEM_CONFIG_INIT(&work, EvtDisconnectWork);
    work.AutomaticSerialization = FALSE;
    status = WdfWorkItemCreate(&work, &attributes, &ctx->DisconnectWork);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    /*
     * Not power-managed: a waiting read would otherwise hold up sleep. Once
     * EvtIoSuspend has closed the channel, transfers are refused anyway.
     */
    WDF_IO_QUEUE_CONFIG_INIT_DEFAULT_QUEUE(&queue, WdfIoQueueDispatchParallel);
    queue.PowerManaged = WdfFalse;
    queue.EvtIoRead = EvtRead;
    queue.EvtIoWrite = EvtWrite;
    status = WdfIoQueueCreate(device, &queue, WDF_NO_OBJECT_ATTRIBUTES, NULL);
    if (!NT_SUCCESS(status)) {
        return status;
    }

    return WdfDeviceCreateDeviceInterface(device, &GUID_DEVINTERFACE_FREAKYPODS, NULL);
}

NTSTATUS
DriverEntry(_In_ PDRIVER_OBJECT DriverObject, _In_ PUNICODE_STRING RegistryPath)
{
    WDF_DRIVER_CONFIG config;

    WDF_DRIVER_CONFIG_INIT(&config, EvtDeviceAdd);
    return WdfDriverCreate(DriverObject, RegistryPath, WDF_NO_OBJECT_ATTRIBUTES, &config, WDF_NO_HANDLE);
}
