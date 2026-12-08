pub const SINGLE_INSTANCE_MUTEX_NAME: &str = "Local\\EchoType_SingleInstance_Mutex";
pub const WAKE_SETTINGS_EVENT_NAME: &str = "Local\\EchoType_WakeSettings_Event";

#[cfg(target_os = "windows")]
mod imp {
    use super::{SINGLE_INSTANCE_MUTEX_NAME, WAKE_SETTINGS_EVENT_NAME};
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE,
        INFINITE,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct SingleInstanceGuard {
        mutex_handle: isize,
        wake_event_handle: isize,
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            unsafe {
                if self.wake_event_handle != 0 {
                    let _ = CloseHandle(HANDLE(self.wake_event_handle as *mut c_void));
                    self.wake_event_handle = 0;
                }
                if self.mutex_handle != 0 {
                    let _ = CloseHandle(HANDLE(self.mutex_handle as *mut c_void));
                    self.mutex_handle = 0;
                }
            }
        }
    }

    pub fn acquire_or_notify() -> Option<SingleInstanceGuard> {
        let mutex_w = to_wide(SINGLE_INSTANCE_MUTEX_NAME);
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(mutex_w.as_ptr())) }.ok()?;
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;

        if already_exists {
            let event_w = to_wide(WAKE_SETTINGS_EVENT_NAME);
            if let Ok(ev) =
                unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(event_w.as_ptr())) }
            {
                unsafe {
                    let _ = SetEvent(ev);
                    let _ = CloseHandle(ev);
                }
            }
            unsafe {
                let _ = CloseHandle(handle);
            }
            return None;
        }

        let event_w = to_wide(WAKE_SETTINGS_EVENT_NAME);
        let wake_event = unsafe { CreateEventW(None, false, false, PCWSTR(event_w.as_ptr())) }.ok();
        Some(SingleInstanceGuard {
            mutex_handle: handle.0 as isize,
            wake_event_handle: wake_event.map(|h| h.0 as isize).unwrap_or(0),
        })
    }

    impl SingleInstanceGuard {
        pub fn spawn_wake_listener<F>(&self, on_wake: F)
        where
            F: Fn() + Send + 'static,
        {
            let raw = self.wake_event_handle;
            if raw == 0 {
                return;
            }
            let _ = std::thread::Builder::new()
                .name("echotype-single-instance".to_string())
                .spawn(move || loop {
                    let status =
                        unsafe { WaitForSingleObject(HANDLE(raw as *mut c_void), INFINITE) };
                    if status == WAIT_OBJECT_0 {
                        on_wake();
                    } else {
                        break;
                    }
                });
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub struct SingleInstanceGuard {}

    pub fn acquire_or_notify() -> Option<SingleInstanceGuard> {
        Some(SingleInstanceGuard {})
    }

    impl SingleInstanceGuard {
        pub fn spawn_wake_listener<F>(&self, _on_wake: F)
        where
            F: Fn() + Send + 'static,
        {
        }
    }
}

pub use imp::{acquire_or_notify, SingleInstanceGuard};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_instance_identifiers_are_local_scoped() {
        assert!(SINGLE_INSTANCE_MUTEX_NAME.starts_with("Local\\EchoType_"));
        assert!(WAKE_SETTINGS_EVENT_NAME.starts_with("Local\\EchoType_"));
    }
}
