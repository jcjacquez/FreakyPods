//! Only one FreakyPods at a time: a new copy asks the old one to quit, waits
//! for it, and takes over. The newest wins so that starting a fresh build or a
//! moved copy just works.
//!
//! The running copy owns a named mutex, which Windows releases when it exits
//! (even if it crashes), and waits on a named event that means "please quit".

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, INFINITE, ResetEvent, SetEvent, WaitForSingleObject,
};
use windows::core::{HSTRING, Result};

const TAKEOVER_TIMEOUT_MS: u32 = 5000;

/// Close any other copy, then call `on_quit` if a newer one asks us to go.
/// Call from the main thread: the mutex belongs to the thread that takes it.
/// Returns false if the old copy is still running after a few seconds.
pub fn take_over(on_quit: impl FnOnce() + Send + 'static) -> Result<bool> {
    // "Local" means per signed-in user session.
    take_over_named(r"Local\FreakyPods", TAKEOVER_TIMEOUT_MS, on_quit)
}

fn take_over_named(name: &str, timeout_ms: u32, on_quit: impl FnOnce() + Send + 'static) -> Result<bool> {
    // SAFETY: plain calls with valid names and handles. The mutex handle is
    // left open on purpose; it must live as long as the program.
    unsafe {
        let quit = CreateEventW(None, false, false, &HSTRING::from(format!("{name}.Quit")))?;
        let mutex = CreateMutexW(None, false, &HSTRING::from(format!("{name}.Running")))?;
        if !acquire(mutex, 0) {
            SetEvent(quit)?;
            if !acquire(mutex, timeout_ms) {
                ResetEvent(quit)?;
                CloseHandle(mutex)?;
                CloseHandle(quit)?;
                return Ok(false);
            }
            // In case the old copy was already on its way out and never saw
            // the request: it must not reach us instead.
            ResetEvent(quit)?;
        }
        let quit = quit.0 as usize; // raw handles are not Send
        std::thread::spawn(move || {
            if WaitForSingleObject(HANDLE(quit as *mut _), INFINITE) == WAIT_OBJECT_0 {
                on_quit();
            }
        });
    }
    Ok(true)
}

/// SAFETY: `mutex` must be a valid mutex handle.
unsafe fn acquire(mutex: HANDLE, timeout_ms: u32) -> bool {
    let r = unsafe { WaitForSingleObject(mutex, timeout_ms) };
    r == WAIT_OBJECT_0 || r == WAIT_ABANDONED
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    /// Threads stand in for copies: a mutex is released when its thread ends.
    #[test]
    fn newest_copy_wins() {
        let name = format!(r"Local\FreakyPods-test-{}", std::process::id());
        let wait = Duration::from_secs(5);
        let (events, log) = channel();
        let copy = |id: u32| {
            let (name, events) = (name.clone(), events.clone());
            std::thread::spawn(move || {
                let (tx, rx) = channel();
                let ok = take_over_named(&name, 5000, move || tx.send(()).unwrap()).unwrap();
                assert!(ok);
                events.send((id, "running")).unwrap();
                if rx.recv_timeout(Duration::from_secs(5)).is_ok() {
                    events.send((id, "quit")).unwrap();
                }
            })
        };
        copy(1);
        assert_eq!(log.recv_timeout(wait).unwrap(), (1, "running"));
        copy(2);
        assert_eq!(log.recv_timeout(wait).unwrap(), (1, "quit"));
        assert_eq!(log.recv_timeout(wait).unwrap(), (2, "running"));
        assert!(log.recv_timeout(Duration::from_millis(200)).is_err(), "copy 2 must keep running");
        copy(3);
        assert_eq!(log.recv_timeout(wait).unwrap(), (2, "quit"));
        assert_eq!(log.recv_timeout(wait).unwrap(), (3, "running"));
    }

    #[test]
    fn gives_up_on_a_stuck_copy() {
        let name = format!(r"Local\FreakyPods-stuck-{}", std::process::id());
        assert!(take_over_named(&name, 100, || {}).unwrap());
        let other = std::thread::spawn(move || take_over_named(&name, 100, || {}).unwrap());
        assert!(!other.join().unwrap());
    }
}
