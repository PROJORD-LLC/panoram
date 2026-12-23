//! Waking the computer for the next alarm, where the system lets a program do it without an
//! administrator's rights.
//!
//! - **Windows**: a waitable timer set to resume the computer (`SetWaitableTimer` with resume
//!   on). It wakes a computer that is asleep (not one that's shut down) when the power plan's
//!   "Allow wake timers" setting is on. Laptops in Modern Standby, and plans that only allow
//!   "important" wake timers on battery, may keep sleeping until the computer wakes by itself.
//! - **macOS**: waking from sleep needs the administrator's rights (`IOPMSchedulePowerEvent`
//!   runs only as root), so it isn't done: the alarm rings once the Mac is awake, if within
//!   `alarm::MISSED`.
//! - **Linux**: waking needs root too (the RTC wake alarm), so it isn't done either.

use chrono::{DateTime, Utc};

/// Sets the computer to wake just before `next` (or cancels the wake when there's none).
pub fn at(next: Option<DateTime<Utc>>) {
    if cfg!(test) {
        return;
    }
    imp::at(next);
}

/// When the computer is woken, ahead of the alarm, so Panoram is running again when it rings.
#[cfg_attr(not(windows), allow(dead_code))]
const AHEAD: chrono::Duration = chrono::Duration::seconds(60);

#[cfg(windows)]
mod imp {
    use super::AHEAD;
    use chrono::{DateTime, Utc};
    use std::sync::Mutex;
    use windows_sys::Win32::Foundation::{CloseHandle, SetLastError, HANDLE};
    use windows_sys::Win32::System::Threading::{CancelWaitableTimer, CreateWaitableTimerExW, SetWaitableTimer, TIMER_ALL_ACCESS};

    /// The one timer, kept for as long as Panoram runs (closing it cancels the wake).
    struct Timer(HANDLE);
    unsafe impl Send for Timer {}

    static TIMER: Mutex<Option<Timer>> = Mutex::new(None);

    /// 100-nanosecond steps from 1601 to 1970.
    const FROM_1601: i64 = 116_444_736_000_000_000;

    pub fn at(next: Option<DateTime<Utc>>) {
        if let Err(e) = set(next) {
            crate::logs::append("clock", &e);
        }
    }

    fn set(next: Option<DateTime<Utc>>) -> Result<(), String> {
        let mut t = TIMER.lock().unwrap_or_else(|e| e.into_inner());
        if t.is_none() {
            // SAFETY: an unnamed timer with no security attributes; the handle is kept in TIMER.
            let h = unsafe { CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), 0, TIMER_ALL_ACCESS) };
            if h.is_null() {
                return Err("couldn't make the wake timer".into());
            }
            *t = Some(Timer(h));
        }
        let Some(Timer(h)) = t.as_ref() else { return Ok(()) };
        match next {
            Some(next) => {
                let when = (next - AHEAD).max(Utc::now() + chrono::Duration::seconds(5));
                // Absolute, in UTC 100-nanosecond steps from 1601 (a positive value).
                let due: i64 = when.timestamp() * 10_000_000 + i64::from(when.timestamp_subsec_nanos() / 100) + FROM_1601;
                // SAFETY: clears the thread's last error, so a stale one isn't read below.
                unsafe { SetLastError(0) };
                // SAFETY: h is a live waitable timer handle; no completion routine.
                let ok = unsafe { SetWaitableTimer(*h, &due, 0, None, std::ptr::null(), 1) };
                // It can succeed and still not wake the computer: then the last error is
                // ERROR_NOT_SUPPORTED (50), when the computer has no wake support.
                let err = std::io::Error::last_os_error();
                if ok == 0 || err.raw_os_error() == Some(50) {
                    return Err(format!("couldn't set the wake timer: {err}"));
                }
            }
            None => {
                // SAFETY: h is a live waitable timer handle.
                unsafe { CancelWaitableTimer(*h) };
            }
        }
        Ok(())
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            // SAFETY: the handle was made by CreateWaitableTimerExW and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    #[cfg(test)]
    mod tests {
        /// Measured by hand (it changes the computer's wake schedule): sets the wake timer two
        /// minutes ahead, so `powercfg /waketimers` lists it, then cancels it.
        #[test]
        #[ignore]
        fn sets_and_cancels_a_wake() {
            super::set(Some(chrono::Utc::now() + chrono::Duration::minutes(3))).unwrap();
            let out = std::process::Command::new("powercfg").arg("/waketimers").output().unwrap();
            println!("{} {}{}", out.status, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            super::set(None).unwrap();
            let after = std::process::Command::new("powercfg").arg("/waketimers").output().unwrap();
            println!("after cancelling: {}", String::from_utf8_lossy(&after.stdout));
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use chrono::{DateTime, Utc};

    pub fn at(_: Option<DateTime<Utc>>) {}
}
