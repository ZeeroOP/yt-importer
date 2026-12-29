//! Child processes: no console window, and the whole process tree ends with
//! its owner (yt-dlp starts ffmpeg and QuickJS itself). If the app crashes,
//! Windows ends the tree through the job, and elsewhere yt-dlp ends itself
//! because nobody reads its output anymore.

use std::ffi::OsStr;
use std::process::Stdio;

use tokio::process::{Child, Command};

pub struct Tree {
    pub child: Child,
    #[cfg(windows)]
    _job: Option<Job>,
    #[cfg(unix)]
    _group: Option<Group>,
}

/// Every child leads a process group of its own.
#[cfg(unix)]
struct Group(i32);

#[cfg(unix)]
impl Drop for Group {
    fn drop(&mut self) {
        // Does nothing when the whole group has already ended.
        unsafe { libc::killpg(self.0, libc::SIGKILL) };
    }
}

pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    #[cfg(unix)]
    cmd.process_group(0);
    for (name, value) in own_environment() {
        match value {
            Some(value) => cmd.env(name, value),
            None => cmd.env_remove(name),
        };
    }
    cmd
}

/// On Linux the app is an AppImage, which points many variables (libraries,
/// themes, plugins) into itself. Other programs, above all the browser, can
/// break when they inherit them. Returns what to change for them.
pub fn own_environment() -> Vec<(String, Option<String>)> {
    match std::env::var("APPDIR") {
        Ok(dir) if cfg!(target_os = "linux") && dir.len() > 1 => without(&dir, std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))),
        _ => Vec::new(),
    }
}

/// Starts the app again once this one has ended. An AppImage that inherits
/// the libraries of the old one does not start on newer systems.
#[cfg(target_os = "linux")]
pub fn start_again() -> std::io::Result<()> {
    let app = std::env::var_os("APPIMAGE").ok_or(std::io::ErrorKind::NotFound)?;
    let wait = r#"i=0; while kill -0 "$0" 2>/dev/null && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done; exec "$1""#;
    let mut cmd = command("sh");
    cmd.arg("-c").arg(wait).arg(std::process::id().to_string()).arg(app).current_dir("/");
    // Nobody reads the output anymore.
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    cmd.as_std_mut().spawn().map(drop)
}

fn without(appdir: &str, vars: impl Iterator<Item = (String, String)>) -> Vec<(String, Option<String>)> {
    vars.filter(|(_, value)| value.contains(appdir))
        .map(|(name, value)| {
            let rest: Vec<&str> = value.split(':').filter(|part| !part.is_empty() && !part.contains(appdir)).collect();
            (name, (!rest.is_empty()).then(|| rest.join(":")))
        })
        .collect()
}

/// Starts `cmd`. Dropping the result kills it and everything it started.
pub fn spawn(cmd: &mut Command) -> std::io::Result<Tree> {
    let child = cmd.spawn()?;
    #[cfg(windows)]
    let _job = child.raw_handle().and_then(|h| Job::around(h as _));
    Ok(Tree {
        #[cfg(unix)]
        _group: child.id().map(|id| Group(id as i32)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_programs_get_a_normal_environment() {
        let vars = [
            ("PATH", "/tmp/.mount_x/usr/bin:/usr/bin:/bin"),
            ("GTK_PATH", "/tmp/.mount_x/usr/lib/gtk-3.0"),
            ("LD_LIBRARY_PATH", "/tmp/.mount_x/usr/lib:"),
            ("HOME", "/home/me"),
        ];
        let changes = without("/tmp/.mount_x", vars.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        assert_eq!(changes, [("PATH".into(), Some("/usr/bin:/bin".into())), ("GTK_PATH".into(), None), ("LD_LIBRARY_PATH".into(), None)]);
    }
}
