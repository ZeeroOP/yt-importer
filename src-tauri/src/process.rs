//! Child processes: no console window, and the whole process tree ends with
//! its owner (yt-dlp starts ffmpeg and QuickJS itself).

use std::ffi::OsStr;
use std::process::Stdio;

use tokio::process::{Child, Command};

pub struct Tree {
    pub child: Child,
    #[cfg(windows)]
    _job: Option<Job>,
}

pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    cmd
}

/// Starts `cmd`. Dropping the result kills it and everything it started.
pub fn spawn(cmd: &mut Command) -> std::io::Result<Tree> {
    let child = cmd.spawn()?;
    #[cfg(windows)]
    let _job = child.raw_handle().and_then(|h| Job::around(h as _));
    Ok(Tree {
        child,
        #[cfg(windows)]
        _job,
    })
}

#[cfg(windows)]
struct Job(windows_sys::Win32::Foundation::HANDLE);

// The handle is only closed, never shared.
#[cfg(windows)]
unsafe impl Send for Job {}
#[cfg(windows)]
unsafe impl Sync for Job {}

#[cfg(windows)]
impl Job {
    fn around(process: windows_sys::Win32::Foundation::HANDLE) -> Option<Self> {
        use windows_sys::Win32::System::JobObjects::*;
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let job = Job(job);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            );
            (ok != 0 && AssignProcessToJobObject(job.0, process) != 0).then_some(job)
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}
