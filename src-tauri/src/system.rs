//! Small pieces of the operating system: free disk space and staying awake.

use std::path::Path;

/// Free bytes on the disk that holds `path`, or None if it cannot be told.
pub fn free_space(path: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &raw mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Keeps the computer from going to sleep while imports run. The screen may
/// still turn off.
pub struct Awake(std::sync::mpsc::Sender<bool>);

impl Awake {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        // Windows ties the request to the thread that made it.
        std::thread::spawn(move || {
            for on in rx {
                #[cfg(windows)]
                unsafe {
                    use windows_sys::Win32::System::Power::*;
                    SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS });
                }
                #[cfg(not(windows))]
                let _ = on;
            }
        });
        Self(tx)
    }

    pub fn set(&self, on: bool) {
        let _ = self.0.send(on);
    }
}
