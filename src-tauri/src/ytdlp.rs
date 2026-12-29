//! Everything that talks to yt-dlp: looking up links, downloading, and turning
//! its errors into something a customer can act on.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::links::Link;
use crate::process;
use crate::tools::Tools;

const NOT_A_BOT: &str = "YouTube wants us to slow down.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// This video cannot be imported, now or later.
    Video,
    /// YouTube asks this connection to slow down.
    SlowDown,
    Offline,
    DiskFull,
    /// Most likely YouTube changed something and yt-dlp needs an update.
    Broken,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Error {
    pub kind: ErrorKind,
    /// For the customer.
    pub message: String,
    /// yt-dlp's own words, for support.
    pub detail: String,
}

impl Error {
    pub fn new(kind: ErrorKind, message: &str, detail: &str) -> Self {
        Self { kind, message: message.into(), detail: detail.into() }
    }

    /// `detail` is one ERROR line, or everything yt-dlp printed.
    fn read(detail: &str) -> Self {
        let text = detail.to_lowercase().replace('\u{2019}', "'");
        let has = |needles: &[&str]| needles.iter().any(|n| text.contains(n));
        let (kind, message) = if has(&["no space left", "not enough space", "errno 28"]) {
            (ErrorKind::DiskFull, "Your disk is full.")
        } else if has(&["not a bot", "http error 429", "too many requests", "rate-limited", "rate limited", "try again later"]) {
            (ErrorKind::SlowDown, NOT_A_BOT)
        } else if has(&["getaddrinfo", "name resolution", "network is unreachable", "failed to resolve", "unreachable host", "unable to connect"]) {
            (ErrorKind::Offline, "No internet connection.")
        } else if has(&["private video", "video is private"]) {
            (ErrorKind::Video, "This video is private. Set it to Unlisted in YouTube Studio, then try again.")
        } else if has(&["members-only", "members only", "available to this channel's members", "join this channel"]) {
            (ErrorKind::Video, "This video is for channel members only. Set it to Unlisted in YouTube Studio, then try again.")
        } else if has(&["confirm your age", "age-restricted", "inappropriate for some users"]) {
            (ErrorKind::Video, "This video is age-restricted. If it is yours, download it in YouTube Studio and upload the file on AlwaysOn.")
        } else if has(&["requires payment", "purchase", "rental"]) {
            (ErrorKind::Video, "This is a paid video, so it can't be imported.")
        } else if has(&["drm protected"]) {
            (ErrorKind::Video, "This video is copy-protected, so it can't be imported.")
        } else if has(&["in your country", "in your location", "geo restriction", "geo-restricted"]) {
            (ErrorKind::Video, "This video is blocked in your country.")
        } else if has(&["premieres in", "will begin in", "live event has not started", "not started yet"]) {
            (ErrorKind::Video, "This video hasn't aired yet.")
        } else if has(&["live stream recording is not available", "recording is not available"]) {
            (ErrorKind::Video, "YouTube has no recording of this stream.")
        } else if has(&["copyright"]) {
            (ErrorKind::Video, "This video was blocked because of a copyright claim.")
        } else if has(&["been removed", "video unavailable", "video is unavailable", "is not available", "no longer available", "account associated", "does not exist", "been terminated"]) && !has(&["requested format"]) {
            (ErrorKind::Video, "This video is no longer available on YouTube.")
        } else if has(&["timed out", "connection reset", "connection aborted", "connection broken", "remote end closed", "incompleteread", "ssl:", "winerror 100"]) {
            (ErrorKind::Offline, "The connection to YouTube was lost.")
        } else {
            (ErrorKind::Broken, "YouTube didn't let us download this video.")
        };
        Self::new(kind, message, detail)
    }
}

/// The highest quality is what streams are sent in, so a larger file would
/// only cost the customer storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    #[serde(rename = "1080p60")]
    Full,
    #[serde(rename = "720p60")]
    Smaller,
    #[serde(rename = "480p")]
    Smallest,
}

impl Quality {
    /// Resolution and frame rate come before the codec: a 1080p60 VP9 is
    /// better than a 720p H.264. yt-dlp takes the best one up to these values,
    /// and the next one above if a video has nothing smaller.
    fn sort(self) -> &'static str {
        match self {
            Self::Full => "res:1080,fps:60,hdr:SDR,vcodec:h264,acodec:m4a",
            Self::Smaller => "res:720,fps:60,hdr:SDR,vcodec:h264,acodec:m4a",
            Self::Smallest => "res:480,fps:60,hdr:SDR,vcodec:h264,acodec:m4a",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Video {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub channel: String,
    pub duration: Option<f64>,
    /// Why it cannot be imported.
    #[serde(default)]
    pub blocked: Option<String>,
}

/// Title of a video whose real one is not known yet.
pub fn placeholder(id: &str) -> String {
    format!("YouTube video {id}")
}

impl Video {
    fn nameless(&self) -> bool {
        self.title == placeholder(&self.id)
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Listing {
    /// Title of the playlist or channel, if the text was exactly one.
    pub title: Option<String>,
    pub videos: Vec<Video>,
    /// Links that led nowhere, with the reason.
    pub problems: Vec<Problem>,
    /// Playlists that pasted video links belong to.
    pub playlists: Vec<String>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Problem {
    pub link: String,
    pub message: String,
}

pub struct YtDlp {
    pub tools: Arc<Tools>,
    pub cache: PathBuf,
}

impl YtDlp {
    fn command(&self) -> Command {
        let mut cmd = process::command(self.tools.ytdlp());
        cmd.args(["--ignore-config", "--no-colors", "--encoding", "utf-8", "--socket-timeout", "30", "--cache-dir"]).arg(&self.cache);
        cmd.args(["--no-js-runtimes", "--js-runtimes"]);
        cmd.arg(format!("quickjs:{}", self.tools.qjs().display()));
        cmd
    }

    /// Lists the videos behind links. Fails only when nothing could be looked
    /// up at all, for example without internet.
    pub async fn look_up(&self, links: &[Link]) -> Result<Listing, Error> {
        enum Found {
            Many(Option<String>, Vec<Video>),
            One(Video),
            Problem(String, Error),
        }
        // Several videos share one process, starting it is the slow part.
        let ids: Vec<&str> = links.iter().filter_map(|l| if let Link::Video { id, .. } = l { Some(id.as_str()) } else { None }).collect();
        let mut jobs: Vec<futures_util::future::BoxFuture<'_, Vec<Found>>> = Vec::new();
        let mut listing = Listing::default();

        let per_job = ids.len().div_ceil(4).max(1);
        let mut chunks: std::collections::VecDeque<&[&str]> = ids.chunks(per_job).collect();
        let mut order = 0;
        for link in links {
            match link {
                Link::Video { list, .. } => {
                    if let Some(list) = list
                        && !listing.playlists.contains(list)
                    {
                        listing.playlists.push(list.clone());
                    }
                    // The job of a chunk stands where its first video was.
                    if order % per_job == 0
                        && let Some(ids) = chunks.pop_front()
                    {
                        jobs.push(Box::pin(async move {
                            let results = self.videos(ids).await;
                            ids.iter()
                                .zip(results)
                                .map(|(id, r)| match r {
                                    Ok(v) => Found::One(v),
                                    Err(e) => Found::Problem(format!("youtu.be/{id}"), e),
                                })
                                .collect()
                        }));
                    }
                    order += 1;
                }
                Link::Playlist { id } => {
                    let url = format!("https://www.youtube.com/playlist?list={id}");
                    jobs.push(Box::pin(async move {
                        vec![match self.playlist(&url).await {
                            Ok((title, videos)) => Found::Many(title, videos),
                            Err(mut e) => {
                                if e.kind == ErrorKind::Broken || e.kind == ErrorKind::Video {
                                    e.message = "This playlist couldn't be opened. If it is private, set it to Unlisted on YouTube and try again.".into();
                                }
                                Found::Problem(url, e)
                            }
                        }]
                    }));
                }
                Link::Channel { url } => jobs.push(Box::pin(async move {
                    // Past streams are what most customers want, and a channel
                    // keeps them apart from normal videos.
                    let whole = url.trim_start_matches("https://www.youtube.com/").split('/').count() == if url.contains("/@") { 1 } else { 2 };
                    let tabs = if whole { vec![format!("{url}/streams"), format!("{url}/videos")] } else { vec![url.clone()] };
                    let results = futures_util::future::join_all(tabs.iter().map(|t| self.playlist(t))).await;
                    let (mut title, mut videos, mut error) = (None, Vec::new(), None);
                    for result in results {
                        match result {
                            Ok((t, v)) => {
                                title = title.or(t);
                                videos.extend(v);
                            }
                            Err(e) => error = Some(e),
                        }
                    }
                    let title = title.map(|t| t.trim_end_matches(" - Videos").trim_end_matches(" - Live").trim_end_matches(" - Shorts").to_string());
                    match error {
                        Some(mut e) if videos.is_empty() => {
                            if e.kind == ErrorKind::Broken || e.kind == ErrorKind::Video {
                                e.message = "No videos were found on this channel.".into();
                            }
                            vec![Found::Problem(url.clone(), e)]
                        }
                        _ => vec![Found::Many(title, videos)],
                    }
                })),
                Link::Other { text } => listing.problems.push(Problem { link: text.clone(), message: explain_other(text) }),
            }
        }

        let single = links.len() == 1;
        let mut first_error = None;
        let mut found = futures_util::stream::iter(jobs).buffered(4);
        while let Some(results) = found.next().await {
            for result in results {
                match result {
                    Found::One(v) => listing.videos.push(v),
                    Found::Many(title, videos) => {
                        if single {
                            listing.title = title;
                        }
                        listing.videos.extend(videos);
                    }
                    Found::Problem(link, e) => {
                        listing.problems.push(Problem { link, message: e.message.clone() });
                        first_error.get_or_insert(e);
                    }
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        listing.videos.retain(|v| seen.insert(v.id.clone()));
        match first_error {
            Some(e) if listing.videos.is_empty() && matches!(e.kind, ErrorKind::Offline | ErrorKind::SlowDown) => Err(e),
            _ => Ok(listing),
        }
    }

    async fn playlist(&self, url: &str) -> Result<(Option<String>, Vec<Video>), Error> {
        let mut cmd = self.command();
        cmd.args(["--flat-playlist", "--dump-single-json", "--", url]);
        let (out, err) = output(&mut cmd).await?;
        let json: Value = serde_json::from_str(out.trim()).map_err(|_| Error::read(last_error(&err)))?;
        let title = json["title"].as_str().map(str::to_string);
        let videos = json["entries"].as_array().into_iter().flatten().filter_map(video).collect();
        Ok((title, videos))
    }

    /// Details of single videos, without the slow part that finds formats.
    async fn videos(&self, ids: &[&str]) -> Vec<Result<Video, Error>> {
        let (mut found, err) = match self.details(ids, true).await {
            Ok(o) => o,
            Err(e) => return ids.iter().map(|_| Err(e.clone())).collect(),
        };
        // A video that cannot be watched comes without a title, and the reason
        // does not say which video it is about. Asking again strictly does.
        let unclear: Vec<&str> = ids.iter().copied().filter(|id| found.get(*id).is_none_or(Video::nameless)).collect();
        let reasons = if unclear.is_empty() { String::new() } else { self.details(&unclear, false).await.map(|(_, err)| err).unwrap_or_default() };
        ids.iter()
            .map(|id| {
                let reason = reasons.lines().find(|l| l.starts_with("ERROR:") && l.contains(&format!("{id}: "))).map(Error::read);
                match (found.remove(*id), reason) {
                    // Without a title it may still download.
                    (Some(v), Some(e)) if v.nameless() && e.kind == ErrorKind::Video => Err(e),
                    (Some(v), _) => Ok(v),
                    (None, Some(e)) => Err(e),
                    (None, None) => Err(Error::read(last_error(&err))),
                }
            })
            .collect()
    }

    async fn details(&self, ids: &[&str], lenient: bool) -> Result<(HashMap<String, Video>, String), Error> {
        let mut cmd = self.command();
        cmd.args(["--ignore-errors", "--no-playlist", "--skip-download"]);
        if lenient {
            cmd.arg("--ignore-no-formats-error");
        }
        cmd.args(["--extractor-args", "youtube:player_skip=js,configs;player_client=web"]);
        cmd.args(["--print", "%(.{id,title,channel,duration,availability,live_status})j", "--"]);
        cmd.args(ids.iter().map(|id| format!("https://www.youtube.com/watch?v={id}")));
        let (out, err) = output(&mut cmd).await?;
        let found = out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter_map(|v| video(&v)).map(|v| (v.id.clone(), v)).collect();
        Ok((found, err))
    }

    /// Downloads one video into `dir` and returns the file. What is already
    /// there from an earlier try is used.
    /// `on` gets the size and quality once they are known, then the progress.
    pub async fn download(&self, id: &str, quality: Quality, dir: &Path, cancel: &CancellationToken, mut on: impl FnMut(Event) + Send) -> Result<PathBuf, Option<Error>> {
        let broken = |e: std::io::Error| Some(Error::new(ErrorKind::Broken, "The download could not be started.", &e.to_string()));
        let mut cmd = self.command();
        cmd.args(["--no-playlist", "--newline", "--no-mtime", "--no-simulate", "--progress", "--no-warnings"]);
        cmd.args(["--retries", "10", "--fragment-retries", "10", "--concurrent-fragments", "4"]);
        cmd.args(["--format", "bv*+ba/b", "--format-sort", quality.sort(), "--merge-output-format", "mp4/mkv"]);
        cmd.arg("--ffmpeg-location").arg(self.tools.ffmpeg_dir());
        cmd.args(["--progress-template", "download:@P %(progress.{status,downloaded_bytes,total_bytes,total_bytes_estimate,speed})j"]);
        cmd.args(["--print", "before_dl:@I %(.{title,filesize,filesize_approx,width,height,fps})j", "--print", "after_move:@F %(filepath)s"]);
        cmd.arg("--output").arg(dir.join("video.%(ext)s"));
        cmd.args(["--", &format!("https://www.youtube.com/watch?v={id}")]);

        std::fs::create_dir_all(dir).map_err(broken)?;
        let mut tree = process::spawn(&mut cmd).map_err(broken)?;
        let mut out = BufReader::new(tree.child.stdout.take().unwrap()).lines();
        let mut err = BufReader::new(tree.child.stderr.take().unwrap()).lines();

        let (mut file, mut errors) = (None, String::new());
        let mut progress = Progress::default();
        let (mut out_open, mut err_open) = (true, true);
        while out_open || err_open {
            tokio::select! {
                () = cancel.cancelled() => return Err(None), // dropping `tree` ends everything
                line = out.next_line(), if out_open => match line {
                    Ok(Some(line)) => {
                        if let Some(info) = line.strip_prefix("@I ").and_then(|l| serde_json::from_str::<Value>(l).ok()) {
                            progress.total = number(&info["filesize"]).or(number(&info["filesize_approx"]));
                            on(Event::Info { size: progress.total, label: label(&info), title: info["title"].as_str().unwrap_or_default().to_string() });
                        } else if let Some(p) = line.strip_prefix("@P ").and_then(|l| serde_json::from_str::<Value>(l).ok()) {
                            progress.update(&p);
                            on(Event::Progress { done: progress.done(), total: progress.total, speed: p["speed"].as_f64() });
                        } else if let Some(path) = line.strip_prefix("@F ") {
                            file = Some(PathBuf::from(path));
                        }
                    }
                    Ok(None) => out_open = false,
                    Err(_) => {}
                },
                line = err.next_line(), if err_open => match line {
                    Ok(Some(line)) => {
                        errors.push_str(&line);
                        errors.push('\n');
                    }
                    Ok(None) => err_open = false,
                    Err(_) => {}
                },
            }
        }
        let status = tree.child.wait().await.map_err(broken)?;
        match file {
            Some(file) if status.success() && file.is_file() => Ok(file),
            _ => Err(Some(Error::read(last_error(&errors)))),
        }
    }
}

pub enum Event {
    Info { size: Option<u64>, label: String, title: String },
    Progress { done: u64, total: Option<u64>, speed: Option<f64> },
}

/// Video and audio are two downloads, shown as one.
#[derive(Default)]
struct Progress {
    total: Option<u64>,
    finished: u64,
    current: u64,
}

impl Progress {
    fn update(&mut self, p: &Value) {
        self.current = number(&p["downloaded_bytes"]).unwrap_or(self.current);
        if p["status"] == "finished" {
            self.finished += number(&p["total_bytes"]).unwrap_or(self.current);
            self.current = 0;
        }
        if self.total.is_none() {
            self.total = number(&p["total_bytes"]).or(number(&p["total_bytes_estimate"]));
        }
    }

    fn done(&self) -> u64 {
        let done = self.finished + self.current;
        self.total.map_or(done, |t| done.min(t))
    }
}

fn number(v: &Value) -> Option<u64> {
    v.as_f64().filter(|n| *n > 0.0).map(|n| n as u64)
}

/// "1080p60". The short side counts, so a vertical 1080x1920 video is 1080p.
fn label(info: &Value) -> String {
    let side = match (number(&info["width"]), number(&info["height"])) {
        (Some(w), Some(h)) => w.min(h),
        (_, Some(h)) => h,
        _ => return String::new(),
    };
    match info["fps"].as_f64() {
        Some(fps) if fps > 31.0 => format!("{side}p{}", fps.round()),
        _ => format!("{side}p"),
    }
}

fn video(entry: &Value) -> Option<Video> {
    let id = entry["id"].as_str()?.to_string();
    let title = entry["title"].as_str().unwrap_or_default();
    let blocked = match (title, entry["availability"].as_str(), entry["live_status"].as_str()) {
        ("[Private video]", ..) | (_, Some("private"), _) => Some("Private. Set it to Unlisted in YouTube Studio to import it."),
        ("[Deleted video]", ..) => Some("Deleted from YouTube"),
        (_, Some("subscriber_only" | "premium_only"), _) => Some("Members only. Set it to Unlisted in YouTube Studio to import it."),
        (_, _, Some("is_live")) => Some("Live right now. Import it when the stream has ended."),
        (_, _, Some("is_upcoming")) => Some("Hasn't aired yet"),
        _ => None,
    };
    Some(Video {
        // yt-dlp's own placeholder is "youtube video #<id>".
        title: if title.is_empty() || title == format!("youtube video #{id}") { placeholder(&id) } else { title.to_string() },
        channel: entry["channel"].as_str().or(entry["uploader"].as_str()).unwrap_or_default().to_string(),
        duration: entry["duration"].as_f64(),
        blocked: blocked.map(str::to_string),
        id,
    })
}

fn explain_other(link: &str) -> String {
    let link = link.to_lowercase();
    if link.contains("twitch.tv") || link.contains("kick.com") {
        "Twitch and Kick links work directly on the AlwaysOn website: Add Media, then Remote."
    } else if link.contains("list=wl") || link.contains("list=ll") || link.contains("list=lm") {
        "Watch Later and Liked Videos are private. Copy the videos to an unlisted playlist first."
    } else if link.contains("list=rd") {
        "This is a YouTube Mix, which never ends. Use a normal playlist or single videos."
    } else if link.contains("youtu") {
        "This isn't a link to a video, playlist or channel."
    } else {
        "This isn't a YouTube link."
    }
    .to_string()
}

async fn output(cmd: &mut Command) -> Result<(String, String), Error> {
    let broken = |e: std::io::Error| Error::new(ErrorKind::Broken, "The downloader could not be started. Please restart the app.", &e.to_string());
    let mut tree = process::spawn(cmd).map_err(broken)?;
    let (mut out, mut err) = (tree.child.stdout.take().unwrap(), tree.child.stderr.take().unwrap());
    let (mut o, mut e) = (Vec::new(), Vec::new());
    use tokio::io::AsyncReadExt;
    let (a, b) = tokio::join!(out.read_to_end(&mut o), err.read_to_end(&mut e));
    a.map_err(broken)?;
    b.map_err(broken)?;
    let _ = tree.child.wait().await;
    Ok((String::from_utf8_lossy(&o).into_owned(), String::from_utf8_lossy(&e).into_owned()))
}

fn last_error(text: &str) -> &str {
    text.lines().rev().find(|l| l.starts_with("ERROR:")).unwrap_or(text).trim()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn explains_errors() {
        use ErrorKind::*;
        for (said, kind) in [
            ("ERROR: [youtube] x: Private video. Sign in if you've been granted access to this video", Video),
            ("ERROR: [youtube] x: Sign in to confirm you\u{2019}re not a bot. Use --cookies-from-browser", SlowDown),
            ("ERROR: [youtube] x: Sign in to confirm your age. This video may be inappropriate for some users.", Video),
            ("ERROR: [youtube] x: Video unavailable. This content isn't available, try again later. The current session has been rate-limited by YouTube", SlowDown),
            ("ERROR: unable to download video data: HTTP Error 429: Too Many Requests", SlowDown),
            ("ERROR: unable to download video data: HTTP Error 403: Forbidden", Broken),
            ("ERROR: [youtube] x: Requested format is not available. Use --list-formats", Broken),
            ("ERROR: [youtube] x: Video unavailable. This video has been removed by the uploader", Video),
            ("ERROR: [youtube] aaaaaaaaaaa: This video is unavailable", Video),
            ("ERROR: [youtube] x: Join this channel to get access to members-only content like this video", Video),
            ("ERROR: [youtube] x: The uploader has not made this video available in your country", Video),
            ("ERROR: [youtube] x: Unable to download API page: [Errno 11001] getaddrinfo failed", Offline),
            ("ERROR: unable to write data: [Errno 28] No space left on device", DiskFull),
            ("Traceback (most recent call last)", Broken),
        ] {
            assert_eq!(Error::read(said).kind, kind, "{said}");
        }
    }

    #[test]
    fn reads_entries() {
        let v = video(&json!({"id": "l5OZu-IrXpw", "title": "SINGULARITY", "duration": 391, "uploader": "Blender Studio", "availability": null})).unwrap();
        assert_eq!((v.title.as_str(), v.channel.as_str(), v.duration, v.blocked), ("SINGULARITY", "Blender Studio", Some(391.0), None));
        assert!(video(&json!({"id": "a", "title": "[Private video]"})).unwrap().blocked.unwrap().contains("Unlisted"));
        assert!(video(&json!({"id": "a", "title": "x", "live_status": "is_live"})).unwrap().blocked.is_some());
        assert_eq!(video(&json!({"id": "a", "title": null})).unwrap().title, "YouTube video a");
        assert!(video(&json!({"id": "a", "title": "youtube video #a"})).unwrap().nameless());
        assert!(video(&json!({"title": "no id"})).is_none());
    }

    #[test]
    fn video_and_audio_count_as_one() {
        let mut p = Progress { total: Some(1100), ..Default::default() };
        p.update(&json!({"status": "downloading", "downloaded_bytes": 500, "total_bytes": 1000}));
        assert_eq!(p.done(), 500);
        p.update(&json!({"status": "finished", "downloaded_bytes": 1000, "total_bytes": 1000}));
        assert_eq!(p.done(), 1000);
        p.update(&json!({"status": "downloading", "downloaded_bytes": 50, "total_bytes": 90}));
        assert_eq!(p.done(), 1050);
        p.update(&json!({"status": "finished", "downloaded_bytes": 120, "total_bytes": 120}));
        assert_eq!(p.done(), 1100); // never above the total
    }

    #[test]
    fn labels() {
        assert_eq!(label(&json!({"width": 1920, "height": 1080, "fps": 60})), "1080p60");
        assert_eq!(label(&json!({"width": 1080, "height": 1920, "fps": 29.97})), "1080p");
        assert_eq!(label(&json!({"width": 640, "height": 360, "fps": null})), "360p");
        assert_eq!(label(&json!({})), "");
    }
}
