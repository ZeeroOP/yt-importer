//! The bundled programs (yt-dlp, FFmpeg, QuickJS), and keeping yt-dlp current.
//!
//! YouTube changes often and old yt-dlp versions stop working, so the app
//! installs new nightly builds itself, the channel yt-dlp recommends for
//! regular users. The bundled copy is the fallback and is never touched.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use tokio::io::AsyncWriteExt;

use crate::process;

const RELEASES: &str = "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases";
/// What the yt-dlp download is called, and the program in it. The Mac one runs
/// on both Apple and Intel chips.
const ASSET: &str = if cfg!(windows) {
    "yt-dlp_win.zip"
} else if cfg!(target_os = "macos") {
    "yt-dlp_macos.zip"
} else {
    "yt-dlp_linux.zip"
};
const EXE: &str = if cfg!(windows) {
    "yt-dlp.exe"
} else if cfg!(target_os = "macos") {
    "yt-dlp_macos"
} else {
    "yt-dlp_linux"
};
/// The Linux app ships yt-dlp packed: the program that makes the AppImage
/// changes every Linux program it finds, and yt-dlp does not survive that.
const ARCHIVE: &str = "yt-dlp.zip";

pub struct Tools {
    bundled: PathBuf,
    installed: PathBuf,
    current: Mutex<(String, PathBuf)>,
    /// Held during an update, so two never run at once and downloads can wait.
    updating: tokio::sync::Mutex<()>,
}

impl Tools {
    /// `bundled` comes with the app, `installed` is where updates go.
    pub fn new(bundled: PathBuf, installed: PathBuf) -> Self {
        let mut current = newest(&bundled, &installed);
        if !current.1.join(EXE).is_file() && bundled.join(ARCHIVE).is_file() {
            match unpack_shipped(&bundled.join(ARCHIVE), &installed, &current.0) {
                Ok(()) => current = newest(&bundled, &installed),
                Err(e) => eprintln!("yt-dlp: {e}"),
            }
        }
        let tools = Self { bundled, installed, current: Mutex::new(current), updating: Default::default() };
        tools.clean_up();
        tools
    }

    pub fn version(&self) -> String {
        self.current.lock().unwrap().0.clone()
    }

    pub fn ytdlp(&self) -> PathBuf {
        self.current.lock().unwrap().1.join(EXE)
    }

    pub fn ffmpeg_dir(&self) -> PathBuf {
        self.bundled.join("ffmpeg")
    }

    pub fn qjs(&self) -> PathBuf {
        self.bundled.join(if cfg!(windows) { "qjs.exe" } else { "qjs" })
    }

    /// Waits for a running update, but not forever.
    pub async fn settled(&self, limit: Duration) {
        let _ = tokio::time::timeout(limit, self.updating.lock()).await;
    }

    /// Installs the newest yt-dlp. Ok(true) if there was a newer one.
    pub async fn update(&self) -> Result<bool, String> {
        let before = self.version();
        let _guard = self.updating.lock().await;
        if self.version() != before {
            return Ok(true); // another update just finished
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(60))
            .build()
            .map_err(text)?;
        // The page of the newest release redirects to its tag. Unlike the
        // GitHub API it has no hourly limit.
        let page = http.get(format!("{RELEASES}/latest")).send().await.and_then(|r| r.error_for_status()).map_err(text)?;
        let version = page.url().path_segments().and_then(|mut s| s.next_back()).unwrap_or_default().to_string();
        if !is_version(&version) {
            return Err(format!("unexpected release name {version:?}"));
        }
        if version <= before {
            return Ok(false);
        }

        let base = format!("{RELEASES}/download/{version}");
        let sums = http.get(format!("{base}/SHA2-256SUMS")).send().await.and_then(|r| r.error_for_status()).map_err(text)?;
        let want = checksum(&sums.text().await.map_err(text)?, ASSET).ok_or("no checksum for this release")?;

        let staging = self.installed.join("new");
        let _ = tokio::fs::remove_dir_all(&staging).await;
        tokio::fs::create_dir_all(&staging).await.map_err(text)?;
        let zip = staging.join(ASSET);
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        let mut response = http.get(format!("{base}/{ASSET}")).send().await.and_then(|r| r.error_for_status()).map_err(text)?;
        let mut file = tokio::fs::File::create(&zip).await.map_err(text)?;
        while let Some(part) = response.chunk().await.map_err(text)? {
            hash.update(&part);
            file.write_all(&part).await.map_err(text)?;
        }
        file.flush().await.map_err(text)?;
        drop(file);
        if hex(hash.finish().as_ref()) != want {
            return Err("the download is damaged".into());
        }

        let unpacked = staging.join("unpacked");
        let (from, to) = (zip.clone(), unpacked.clone());
        tokio::task::spawn_blocking(move || unpack(&from, &to)).await.map_err(text)??;

        // Never switch to a build that does not even start here.
        let reported = run_version(&unpacked.join(EXE)).await?;
        if reported != version {
            return Err(format!("the new version reports {reported:?} instead of {version:?}"));
        }
        let home = self.installed.join(&version);
        let _ = tokio::fs::remove_dir_all(&home).await;
        rename(&unpacked, &home).await?;
        let _ = tokio::fs::remove_dir_all(&staging).await;
        *self.current.lock().unwrap() = (version, home);
        Ok(true)
    }

    /// Removes versions that are no longer the newest. Only at start, when
    /// none of them can be running.
    fn clean_up(&self) {
        let current = self.current.lock().unwrap().1.clone();
        for entry in std::fs::read_dir(&self.installed).into_iter().flatten().flatten() {
            if entry.path() != current {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

fn unpack(zip: &Path, to: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip).map_err(text)?;
    zip::ZipArchive::new(file).map_err(text)?.extract(to).map_err(text)
}

/// Takes a second, once. After that it is like an update that was installed.
fn unpack_shipped(zip: &Path, installed: &Path, version: &str) -> Result<(), String> {
    let staging = installed.join("new");
    let _ = std::fs::remove_dir_all(&staging);
    unpack(zip, &staging)?;
    let home = installed.join(version);
    let _ = std::fs::remove_dir_all(&home);
    std::fs::rename(staging, home).map_err(text)
}

/// Virus scanners hold new files open for a moment.
async fn rename(from: &Path, to: &Path) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..20 {
        match tokio::fs::rename(from, to).await {
            Ok(()) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Err(last)
}

fn newest(bundled: &Path, installed: &Path) -> (String, PathBuf) {
    let shipped = std::fs::read_to_string(bundled.join("yt-dlp.version")).unwrap_or_default().trim().to_string();
    std::fs::read_dir(installed)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join(EXE).is_file())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .filter(|(v, _)| is_version(v) && *v >= shipped)
        .max()
        .unwrap_or((shipped, bundled.join("yt-dlp")))
}

/// 2026.12.22.232701: zero-padded, so versions sort as text.
fn is_version(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() >= 3 && parts[0].len() == 4 && parts[1].len() == 2 && parts[2].len() == 2 && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

async fn run_version(exe: &Path) -> Result<String, String> {
    let tree = process::spawn(process::command(exe).args(["--ignore-config", "--version"])).map_err(text)?;
    let output = tokio::time::timeout(Duration::from_secs(90), tree.child.wait_with_output())
        .await
        .map_err(|_| "the new version does not start")?
        .map_err(text)?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn checksum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.split_once(char::is_whitespace)?;
        (file.trim_start_matches([' ', '*']) == name && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_newest_complete_version() {
        let dir = tempfile::tempdir().unwrap();
        let (bundled, installed) = (dir.path().join("bundled"), dir.path().join("installed"));
        let add = |version: &str, complete: bool| {
            std::fs::create_dir_all(installed.join(version)).unwrap();
            if complete {
                std::fs::write(installed.join(version).join(EXE), "").unwrap();
            }
        };
        std::fs::create_dir_all(&bundled).unwrap();
        std::fs::write(bundled.join("yt-dlp.version"), "2026.12.10.232701\n").unwrap();

        assert_eq!(newest(&bundled, &installed).1, bundled.join("yt-dlp"));
        add("2026.12.01.232701", true); // older than the bundled one
        assert_eq!(newest(&bundled, &installed).0, "2026.12.10.232701");
        add("2026.12.20.232701", true);
        add("2026.12.21.232701", false); // interrupted
        add("new", true);
        let tools = Tools::new(bundled, installed.clone());
        assert_eq!(tools.version(), "2026.12.20.232701");
        assert_eq!(tools.ytdlp(), installed.join("2026.12.20.232701").join(EXE));
        let left: Vec<_> = std::fs::read_dir(&installed).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["2026.12.20.232701"]);
    }

    #[test]
    fn unpacks_the_shipped_archive_once() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let (bundled, installed) = (dir.path().join("bundled"), dir.path().join("installed"));
        std::fs::create_dir_all(&bundled).unwrap();
        std::fs::write(bundled.join("yt-dlp.version"), "2026.12.10.232701\n").unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(bundled.join(ARCHIVE)).unwrap());
        zip.start_file(EXE, zip::write::SimpleFileOptions::default().unix_permissions(0o755)).unwrap();
        zip.write_all(b"program").unwrap();
        zip.finish().unwrap();

        let tools = Tools::new(bundled.clone(), installed.clone());
        assert_eq!(tools.version(), "2026.12.10.232701");
        assert_eq!(std::fs::read(tools.ytdlp()).unwrap(), b"program");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(tools.ytdlp()).unwrap().permissions().mode() & 0o111, 0o111);
        }
        std::fs::write(tools.ytdlp(), "same file").unwrap();
        assert_eq!(std::fs::read(Tools::new(bundled, installed).ytdlp()).unwrap(), b"same file");
    }

    #[test]
    fn reads_checksums() {
        let hash = "6BE9726be47e6321408b630576fb0a9ff94d9b964663c72ad3054002aa318665";
        let sums = format!("aa  yt-dlp\n{hash}  yt-dlp_win.zip\n");
        assert_eq!(checksum(&sums, "yt-dlp_win.zip"), Some(hash.to_ascii_lowercase()));
        assert_eq!(checksum(&sums, "yt-dlp_win_x86.zip"), None);
    }

    /// Downloads the real thing. `cargo test -- --ignored`
    #[tokio::test]
    #[ignore = "needs the internet"]
    async fn installs_the_real_nightly() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("yt-dlp.version"), "2026.01.01").unwrap();
        let tools = Tools::new(dir.path().into(), dir.path().join("installed"));
        assert_eq!(tools.update().await, Ok(true));
        assert!(tools.version().as_str() > "2026.12");
        assert_eq!(run_version(&tools.ytdlp()).await.unwrap(), tools.version());
        assert_eq!(tools.update().await, Ok(false));
    }
}
