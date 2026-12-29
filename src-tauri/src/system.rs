//! Small pieces of the operating system: free disk space, staying awake, the
//! name of the computer, and keeping the API key.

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
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let ok = unsafe { libc::statvfs(path.as_ptr(), &raw mut stat) };
        // Macs use a smaller number type here, Linux does not.
        #[allow(clippy::useless_conversion)]
        let blocks = u64::from(stat.f_bavail);
        (ok == 0).then(|| blocks * stat.f_frsize)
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
            #[cfg(unix)]
            let mut helper: Option<std::process::Child> = None;
            for on in rx {
                #[cfg(windows)]
                unsafe {
                    use windows_sys::Win32::System::Power::*;
                    SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS });
                }
                #[cfg(unix)]
                if !on {
                    if let Some(mut child) = helper.take() {
                        unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
                        let _ = child.wait();
                    }
                } else if helper.is_none() {
                    helper = stay_awake().spawn().ok();
                }
            }
        });
        Self(tx)
    }

    pub fn set(&self, on: bool) {
        let _ = self.0.send(on);
    }
}

/// Part of the system, and ends with this app, even after a crash.
#[cfg(unix)]
fn stay_awake() -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let me = std::process::id().to_string();
    let mut cmd;
    if cfg!(target_os = "macos") {
        cmd = std::process::Command::new("/usr/bin/caffeinate");
        cmd.args(["-i", "-w", &me]);
    } else {
        cmd = std::process::Command::new("systemd-inhibit");
        cmd.args(["--what=idle:sleep", "--who=AlwaysOn Importer", "--why=Importing videos", "tail", "-f", "/dev/null", "--pid", &me]);
    }
    cmd.process_group(0).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    cmd
}

/// Shown on the website when the app is connected.
pub fn computer_name() -> String {
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok();
    #[cfg(target_os = "macos")]
    let name = std::process::Command::new("/usr/sbin/scutil")
        .args(["--get", "ComputerName"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string());
    #[cfg(target_os = "linux")]
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").ok().map(|s| s.trim().to_string());
    name.filter(|n| !n.is_empty()).unwrap_or_else(|| "My computer".into())
}

/// Where the API key is kept.
///
/// Windows: the Credential Manager. Elsewhere: a file only this user can read.
/// The Mac Keychain ties an entry to the signature of the app, and without a
/// paid Apple certificate that changes with every update, so macOS would ask
/// for the password after each one. Not every Linux system has a keyring.
pub struct KeyStore {
    #[cfg(windows)]
    name: String,
    #[cfg(unix)]
    file: std::path::PathBuf,
}

#[cfg(windows)]
impl KeyStore {
    /// `site` is None for the normal website.
    pub fn new(_dir: &Path, site: Option<&str>) -> Self {
        Self { name: site.map_or("AlwaysOn Importer".into(), |s| format!("AlwaysOn Importer ({s})")) }
    }

    pub fn get(&self) -> Option<String> {
        keyring::Entry::new(&self.name, "api-key").ok()?.get_password().ok()
    }

    pub fn set(&self, key: Option<&str>) -> Result<(), String> {
        let entry = keyring::Entry::new(&self.name, "api-key").map_err(|e| e.to_string())?;
        match key {
            Some(key) => entry.set_password(key).map_err(|e| format!("Windows couldn't store the sign-in: {e}")),
            None => {
                let _ = entry.delete_credential();
                Ok(())
            }
        }
    }
}

#[cfg(unix)]
impl KeyStore {
    pub fn new(dir: &Path, site: Option<&str>) -> Self {
        let name = match site {
            None => "api-key".to_string(),
            Some(site) => format!("api-key-{}", site.replace(|c: char| !c.is_ascii_alphanumeric(), "-")),
        };
        Self { file: dir.join(name) }
    }

    pub fn get(&self) -> Option<String> {
        std::fs::read_to_string(&self.file).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    pub fn set(&self, key: Option<&str>) -> Result<(), String> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        // Always a new file, so an old one with other rights is never reused.
        let _ = std::fs::remove_file(&self.file);
        let Some(key) = key else { return Ok(()) };
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.file)
            .and_then(|mut f| f.write_all(key.as_bytes()))
            .map_err(|e| format!("The sign-in couldn't be stored: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_free_space() {
        assert!(free_space(&std::env::temp_dir()).unwrap() > 1_000_000);
        assert_eq!(free_space(Path::new("/no/such/folder")), None);
    }

    #[test]
    fn keeps_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::new(dir.path(), Some("http://unit.test"));
        store.set(Some("first")).unwrap();
        store.set(Some("second")).unwrap();
        assert_eq!(store.get().as_deref(), Some("second"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = dir.path().join("api-key-http---unit-test");
            assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        store.set(None).unwrap();
        assert_eq!(store.get(), None);
    }
}
