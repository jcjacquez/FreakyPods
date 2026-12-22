# Compiles the driver into target\driver. Needs no admin rights, installs nothing.
#
# Needs Visual Studio Build Tools (C++), the Windows 11 SDK 10.0.26100, and
# Microsoft's WDK NuGet package (microsoft.windows.wdk.x64) unpacked into .wdk.
param([switch]$Analyze)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$out  = Join-Path $root 'target\driver'
$wdk  = Join-Path $root '.wdk\c'
$ver  = '10.0.26100.0'
$sdk  = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\Include\$ver"
$kmdf = '1.15'
if (-not (Test-Path "$wdk\Include\$ver\km\ntddk.h")) { throw "WDK not found in $wdk (see README, Building the driver)" }

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'Visual Studio C++ build tools not found' }
$msvc = (Get-ChildItem "$vs\VC\Tools\MSVC" | Sort-Object { [version]$_.Name } | Select-Object -Last 1).FullName
$bin  = "$msvc\bin\Hostx64\x64"

New-Item -ItemType Directory -Force $out, "$out\obj" | Out-Null
$cl = @('/nologo', '/c', '/kernel', '/W4', '/WX', '/O2', '/Zi', '/GS', '/Gz', '/guard:cf', '/Zp8', '/GF', '/Gy',
    '/D_AMD64_', '/DAMD64', '/D_WIN64', '/D_WIN32_WINNT=0x0A00', '/DWINVER=0x0A00', '/DNTDDI_VERSION=0x0A000004',
    '/DKMDF_VERSION_MAJOR=1', '/DKMDF_VERSION_MINOR=15', '/DPOOL_NX_OPTIN=1', '/DNDEBUG',
    '/external:W0', "/external:I$wdk\Include\$ver\km", "/external:I$wdk\Include\$ver\shared", "/external:I$sdk\shared",
    "/external:I$wdk\Include\$ver\km\crt", "/external:I$wdk\Include\wdf\kmdf\$kmdf", "/external:I$msvc\include",
    "/Fo$out\obj\", "/Fd$out\obj\freakypods.pdb")
if ($Analyze) { $cl += '/analyze', '/analyze:external-' }
& "$bin\cl.exe" @cl "$PSScriptRoot\freakypods.c"
if ($LASTEXITCODE) { throw 'compile failed' }

& "$bin\link.exe" /nologo /DRIVER /SUBSYSTEM:NATIVE,10.00 /MACHINE:X64 /ENTRY:FxDriverEntry /NODEFAULTLIB `
    /INCREMENTAL:NO /OPT:REF /OPT:ICF /RELEASE /DEBUG /GUARD:CF /NXCOMPAT /DYNAMICBASE /WX `
    "/PDB:$out\freakypods.pdb" "/OUT:$out\freakypods.sys" "$out\obj\freakypods.obj" `
    "/LIBPATH:$wdk\Lib\$ver\km\x64" "/LIBPATH:$wdk\Lib\wdf\kmdf\x64\$kmdf" `
    BufferOverflowFastFailK.lib ntoskrnl.lib hal.lib WdfLdr.lib WdfDriverEntry.lib
if ($LASTEXITCODE) { throw 'link failed' }

Copy-Item "$PSScriptRoot\freakypods.inf" $out
& "$wdk\tools\$ver\x64\infverif.exe" /v /w "$out\freakypods.inf"
if ($LASTEXITCODE) { throw 'INF check failed' }
Write-Host "Built $out\freakypods.sys (not signed yet; install.ps1 does that)"
