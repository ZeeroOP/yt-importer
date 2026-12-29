//! The import queue: one download and one upload at a time, side by side.
//! Everything survives a crash, a restart and a lost connection.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::api::{self, Account, Api, Upload};
use crate::system::{Awake, free_space};
use crate::ytdlp::{Error, ErrorKind, Event, Quality, Video, YtDlp, placeholder};

/// Finished downloads that may wait for their upload. Keeps disk use low.
const READY_LIMIT: usize = 2;
/// Tries per video when YouTube refuses for unknown reasons.
const MAX_TRIES: u32 = 3;
/// Disk space that always stays free.
const SPARE_DISK: u64 = 2 << 30;
const SLOW_DOWN: Duration = Duration::from_secs(10 * 60);
/// How often to look whether the storage or plan problem is solved.
const RECHECK: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Waiting,
    Downloading,
    /// Downloaded, waits for its upload.
    Ready,
    Uploading,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub duration: Option<f64>,
    pub quality: Quality,
    pub status: Status,
    /// The quality YouTube really had, like "1080p60".
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub error: Option<Error>,
    #[serde(default)]
    tries: u32,
    #[serde(default)]
    file: Option<PathBuf>,
    /// Identifies the downloaded file towards the server.
    #[serde(default)]
    fingerprint: String,
}

/// Why nothing is happening, when something should.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Hold {
    /// `until` in Unix milliseconds.
    SlowDown { until: u64 },
    DiskFull { need: u64 },
    StorageFull,
    PlanNeeded,
    SignedOut,
    Offline,
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    items: Vec<Item>,
    paused: bool,
    /// Videos imported before, to point out repeats.
    history: Vec<String>,
}

struct State {
    saved: Saved,
    hold: Option<Hold>,
    account: Option<Account>,
    api: Option<Api>,
    /// Running work by video, to stop it.
    running: HashMap<String, CancellationToken>,
}

#[derive(Clone, Serialize)]
pub struct Snapshot {
    pub items: Vec<Item>,
    pub paused: bool,
    pub hold: Option<Hold>,
    pub account: Option<Account>,
    pub signed_in: bool,
}

#[derive(Clone, Serialize)]
pub struct ProgressEvent {
    pub id: String,
    pub done: u64,
    pub total: u64,
    pub speed: Option<f64>,
}

pub enum Notice {
    Changed,
    Progress(ProgressEvent),
    /// Nothing left to do: (imported, failed) since the queue started.
    Finished(usize, usize),
}

pub struct Queue {
    file: PathBuf,
    work: PathBuf,
    ytdlp: YtDlp,
    state: Mutex<State>,
    /// Woken on every change that may give a worker something to do.
    wake: Notify,
    tell: Box<dyn Fn(Notice) + Send + Sync>,
    awake: Awake,
    /// Buttons call from the window's thread, where `tokio::spawn` would end
    /// the whole app.
    runtime: tokio::runtime::Handle,
    /// Imported and failed since the queue was last empty.
    tally: Mutex<(usize, usize)>,
}

impl Queue {
    pub fn load(dir: &Path, ytdlp: YtDlp, tell: impl Fn(Notice) + Send + Sync + 'static) -> Arc<Self> {
        let file = dir.join("queue.json");
        let mut saved: Saved = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for item in &mut saved.items {
            // Whatever ran when the app ended carries on where it stopped.
            let downloaded = item.file.as_deref().is_some_and(Path::is_file);
            item.status = match item.status {
                Status::Downloading => Status::Waiting,
                Status::Ready | Status::Uploading if downloaded => Status::Ready,
                Status::Ready | Status::Uploading => Status::Waiting,
                other => other,
            };
        }
        let queue = Arc::new(Self {
            file,
            work: dir.join("work"),
            ytdlp,
            state: Mutex::new(State { saved, hold: None, account: None, api: None, running: HashMap::new() }),
            wake: Notify::new(),
            tell: Box::new(tell),
            awake: Awake::new(),
            runtime: tokio::runtime::Handle::current(),
            tally: Mutex::new((0, 0)),
        });
        queue.clean_work_dir();
        queue
    }

    /// Starts the two workers.
    pub fn start(self: &Arc<Self>) {
        let (a, b, c) = (self.clone(), self.clone(), self.clone());
        tokio::spawn(async move { a.download_worker().await });
        tokio::spawn(async move { b.upload_worker().await });
        tokio::spawn(async move { c.watch_account().await });
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn ytdlp(&self) -> &YtDlp {
        &self.ytdlp
    }

    pub fn snapshot(&self) -> Snapshot {
        let s = self.lock();
        Snapshot { items: s.saved.items.clone(), paused: s.saved.paused, hold: s.hold.clone(), account: s.account.clone(), signed_in: s.api.is_some() }
    }

    /// Something is running or will run without the customer doing anything.
    pub fn busy(&self) -> bool {
        let s = self.lock();
        !s.saved.paused && s.api.is_some() && s.saved.items.iter().any(|i| !matches!(i.status, Status::Done | Status::Failed))
    }

    pub fn imported_before(&self, id: &str) -> bool {
        self.lock().saved.history.iter().any(|h| h == id)
    }

    /// Changes the state, saves it, and tells the window and the workers.
    fn change<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        let result = {
            let mut s = self.lock();
            let result = f(&mut s);
            if let Err(e) = save(&self.file, &s.saved) {
                eprintln!("could not save the queue: {e}");
            }
            result
        };
        self.awake.set(self.busy() && matches!(self.lock().hold, None | Some(Hold::Offline | Hold::SlowDown { .. })));
        (self.tell)(Notice::Changed);
        self.wake.notify_waiters();
        result
    }

    fn update(&self, id: &str, f: impl FnOnce(&mut Item)) {
        self.change(|s| {
            if let Some(item) = s.saved.items.iter_mut().find(|i| i.id == id) {
                f(item);
            }
        });
    }

    // What the customer can do

    pub fn sign_in(&self, api: Api, account: Option<Account>) {
        self.change(|s| {
            s.api = Some(api);
            s.account = account.or(s.account.take());
            s.hold = None;
        });
    }

    pub fn sign_out(&self) {
        self.change(|s| {
            s.api = None;
            s.account = None;
            s.hold = None;
            s.running.values().for_each(CancellationToken::cancel);
        });
    }

    pub fn add(&self, videos: Vec<Video>, quality: Quality) {
        self.change(|s| {
            for v in videos {
                match s.saved.items.iter_mut().find(|i| i.id == v.id) {
                    Some(old) if !matches!(old.status, Status::Done | Status::Failed) => continue,
                    Some(_) => s.saved.items.retain(|i| i.id != v.id),
                    None => {}
                }
                s.saved.items.push(Item {
                    id: v.id,
                    title: v.title,
                    duration: v.duration,
                    quality,
                    status: Status::Waiting,
                    label: String::new(),
                    size: 0,
                    error: None,
                    tries: 0,
                    file: None,
                    fingerprint: String::new(),
                });
            }
            s.saved.paused = false;
        });
    }

    pub fn pause(&self) {
        self.change(|s| {
            s.saved.paused = true;
            s.running.values().for_each(CancellationToken::cancel);
        });
    }

    /// Also "Try again" after a hold.
    pub fn resume(&self) {
        self.change(|s| {
            s.saved.paused = false;
            s.hold = None;
        });
    }

    pub fn retry(&self, id: Option<&str>) {
        self.change(|s| {
            for item in s.saved.items.iter_mut().filter(|i| i.status == Status::Failed && id.is_none_or(|id| i.id == id)) {
                restart(item);
            }
            s.saved.paused = false;
        });
    }

    /// Takes a video out of the list, whatever it is doing.
    pub fn remove(self: &Arc<Self>, id: &str) {
        let removed = self.change(|s| {
            if let Some(token) = s.running.get(id) {
                token.cancel();
            }
            let index = s.saved.items.iter().position(|i| i.id == id)?;
            Some((s.saved.items.remove(index), s.api.clone()))
        });
        let Some((item, api)) = removed else { return };
        let queue = self.clone();
        self.runtime.spawn(async move {
            // The upload has just been told to stop.
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let (Status::Uploading | Status::Ready, Some(api)) = (item.status, api) {
                let title = item.title.clone();
                api.discard(Upload { path: Path::new(""), title: &title, file_name: &file_name(&item), fingerprint: &item.fingerprint }, item.size).await;
            }
            if !queue.lock().saved.items.iter().any(|i| i.id == item.id) {
                remove_dir(&queue.work.join(&item.id)).await;
            }
        });
    }

    pub fn clear_finished(&self) {
        self.change(|s| s.saved.items.retain(|i| i.status != Status::Done));
    }

    /// After a yt-dlp update: whatever failed because of YouTube gets
    /// another chance.
    pub fn downloader_updated(&self) {
        self.change(|s| {
            for item in &mut s.saved.items {
                if item.status == Status::Failed && item.error.as_ref().is_some_and(|e| e.kind == ErrorKind::Broken) {
                    restart(item);
                }
            }
        });
    }

    // Workers

    /// Waits until `pick` finds work. It also marks the item as running.
    async fn next(&self, pick: impl Fn(&State) -> Option<Item>, status: Status) -> (Item, Api, CancellationToken) {
        loop {
            let woken = self.wake.notified();
            tokio::pin!(woken);
            woken.as_mut().enable(); // do not miss a change made after the check
            let work = {
                let mut s = self.lock();
                match s.api.clone() {
                    Some(api) if !s.saved.paused => pick(&s).map(|item| {
                        let token = CancellationToken::new();
                        s.running.insert(item.id.clone(), token.clone());
                        if let Some(i) = s.saved.items.iter_mut().find(|i| i.id == item.id) {
                            i.status = status;
                            i.error = None;
                        }
                        (item, api, token)
                    }),
                    _ => None,
                }
            };
            if let Some(work) = work {
                self.change(|_| ());
                return work;
            }
            woken.await;
        }
    }

    async fn download_worker(self: Arc<Self>) {
        loop {
            let (item, api, cancel) = self
                .next(
                    |s| {
                        let ready = s.saved.items.iter().filter(|i| matches!(i.status, Status::Ready | Status::Uploading)).count();
                        // Offline does not block: trying is how to find out.
                        let free = matches!(s.hold, None | Some(Hold::Offline)) && ready < READY_LIMIT;
                        s.saved.items.iter().find(|i| free && i.status == Status::Waiting).cloned()
                    },
                    Status::Downloading,
                )
                .await;
            // An outdated yt-dlp would only fail.
            self.ytdlp.tools.settled(Duration::from_secs(120)).await;
            let result = self.download(&item, &api, &cancel).await;
            self.finish_download(&item.id, result).await;
        }
    }

    async fn download(&self, item: &Item, api: &Api, cancel: &CancellationToken) -> Result<(PathBuf, u64), Stop> {
        let account = match api.account().await {
            Ok(a) => a,
            Err(e) => return Err(Stop::Api(e)),
        };
        let taken: u64 = self.lock().saved.items.iter().filter(|i| matches!(i.status, Status::Ready | Status::Uploading)).map(|i| i.size).sum();
        let cloud = account.free().saturating_sub(taken);
        let paid = account.paid();
        self.change(|s| s.account = Some(account));
        if !paid {
            return Err(Stop::Hold(Hold::PlanNeeded));
        }

        let dir = self.work.join(&item.id);
        let _ = std::fs::create_dir_all(&dir);
        let too_big = Mutex::new(None);
        let mut shown = Instant::now() - Duration::from_secs(1);
        let watch = cancel.child_token();
        let file = self
            .ytdlp
            .download(&item.id, item.quality, &dir, &watch, |event| match event {
                Event::Info { size, label, title } => {
                    let size = size.unwrap_or(0);
                    // The parts and the finished file exist side by side.
                    let need = size * 2 + SPARE_DISK;
                    if size > cloud {
                        *too_big.lock().unwrap() = Some(Hold::StorageFull);
                        watch.cancel();
                    } else if free_space(&dir).is_some_and(|free| free < need) {
                        *too_big.lock().unwrap() = Some(Hold::DiskFull { need });
                        watch.cancel();
                    }
                    self.change(|s| {
                        if s.hold == Some(Hold::Offline) {
                            s.hold = None;
                        }
                        if let Some(i) = s.saved.items.iter_mut().find(|i| i.id == item.id) {
                            (i.size, i.label) = (size, label);
                            if i.title == placeholder(&i.id) && !title.is_empty() {
                                i.title = title;
                            }
                        }
                    });
                }
                Event::Progress { done, total, speed } => {
                    if shown.elapsed() > Duration::from_millis(250) {
                        shown = Instant::now();
                        (self.tell)(Notice::Progress(ProgressEvent { id: item.id.clone(), done, total: total.unwrap_or(0), speed }));
                    }
                }
            })
            .await
            .map_err(|e| match (too_big.lock().unwrap().take(), e) {
                (Some(hold), _) => Stop::Hold(hold),
                (None, Some(e)) => Stop::YouTube(e),
                (None, None) => Stop::Cancelled,
            })?;
        let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        Ok((file, size))
    }

    async fn finish_download(&self, id: &str, result: Result<(PathBuf, u64), Stop>) {
        self.lock().running.remove(id);
        let stop = match result {
            Ok((file, size)) => {
                self.change(|s| {
                    if s.hold == Some(Hold::Offline) {
                        s.hold = None;
                    }
                    if let Some(i) = s.saved.items.iter_mut().find(|i| i.id == id) {
                        i.status = Status::Ready;
                        i.size = size;
                        i.file = Some(file);
                        i.fingerprint = format!("importer:{}", uuid::Uuid::new_v4().simple());
                    }
                });
                return;
            }
            Err(stop) => stop,
        };
        match stop {
            Stop::Cancelled => self.update(id, |i| i.status = Status::Waiting),
            Stop::Hold(hold) => self.hold(id, Status::Waiting, hold),
            Stop::Api(e) => self.api_problem(id, Status::Waiting, e).await,
            Stop::YouTube(e) => match e.kind {
                ErrorKind::SlowDown => {
                    let until = SystemTime::now() + SLOW_DOWN;
                    let until = until.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
                    self.hold(id, Status::Waiting, Hold::SlowDown { until });
                }
                ErrorKind::DiskFull => self.hold(id, Status::Waiting, Hold::DiskFull { need: SPARE_DISK }),
                ErrorKind::Offline => {
                    self.hold(id, Status::Waiting, Hold::Offline);
                    self.rest(Duration::from_secs(15)).await;
                }
                ErrorKind::Video => self.fail(id, e),
                ErrorKind::Broken => {
                    let mut tries = 0;
                    self.update(id, |i| {
                        i.tries += 1;
                        tries = i.tries;
                    });
                    // Usually fixed by a newer yt-dlp. What was downloaded so
                    // far may be from an expired link, so start clean.
                    let updated = self.ytdlp.tools.update().await.unwrap_or(false);
                    remove_dir(&self.work.join(id)).await;
                    if updated {
                        self.downloader_updated();
                    }
                    if updated || tries < MAX_TRIES {
                        self.update(id, |i| i.status = Status::Waiting);
                        self.rest(Duration::from_secs(5)).await;
                    } else {
                        self.fail(id, e);
                    }
                }
            },
        }
    }

    async fn upload_worker(self: Arc<Self>) {
        loop {
            let (item, api, cancel) = self
                .next(
                    |s| {
                        let free = !matches!(s.hold, Some(Hold::StorageFull | Hold::PlanNeeded | Hold::SignedOut));
                        s.saved.items.iter().find(|i| free && i.status == Status::Ready).cloned()
                    },
                    Status::Uploading,
                )
                .await;
            let Some(path) = item.file.clone() else {
                self.update(&item.id, |i| i.status = Status::Waiting);
                continue;
            };
            let name = file_name(&item);
            let started = Mutex::new((Instant::now(), None::<u64>, Instant::now() - Duration::from_secs(1)));
            let upload = Upload { path: &path, title: &item.title, file_name: &name, fingerprint: &item.fingerprint };
            let result = api
                .upload(
                    upload,
                    &cancel,
                    |done| {
                        let mut t = started.lock().unwrap();
                        let first = *t.1.get_or_insert(done);
                        if t.2.elapsed() < Duration::from_millis(250) && done < item.size {
                            return;
                        }
                        t.2 = Instant::now();
                        let speed = (done.saturating_sub(first)) as f64 / t.0.elapsed().as_secs_f64().max(0.5);
                        (self.tell)(Notice::Progress(ProgressEvent { id: item.id.clone(), done, total: item.size, speed: Some(speed).filter(|s| *s > 0.0) }));
                    },
                    |retrying| {
                        let offline = self.lock().hold == Some(Hold::Offline);
                        if retrying && !offline {
                            self.change(|s| {
                                s.hold.get_or_insert(Hold::Offline);
                            });
                        } else if !retrying && offline {
                            self.change(|s| s.hold = None);
                        }
                    },
                )
                .await;
            self.lock().running.remove(&item.id);
            match result {
                Ok(()) => {
                    remove_dir(&self.work.join(&item.id)).await;
                    self.change(|s| {
                        if !s.saved.history.contains(&item.id) {
                            s.saved.history.push(item.id.clone());
                        }
                        if let Some(a) = &mut s.account {
                            a.storage_used_bytes += item.size;
                        }
                        if let Some(i) = s.saved.items.iter_mut().find(|i| i.id == item.id) {
                            i.status = Status::Done;
                            i.file = None;
                        }
                    });
                    self.count(true);
                }
                Err(api::Error::Cancelled) => self.update(&item.id, |i| i.status = Status::Ready),
                Err(api::Error::Refused(reason)) => {
                    remove_dir(&self.work.join(&item.id)).await;
                    self.fail(&item.id, Error::new(ErrorKind::Video, "AlwaysOn didn't accept this video.", &reason));
                }
                Err(e) => self.api_problem(&item.id, Status::Ready, e).await,
            }
        }
    }

    /// Puts the video back and stops until the reason is gone.
    fn hold(&self, id: &str, back: Status, hold: Hold) {
        self.change(|s| {
            s.hold = Some(hold);
            if let Some(i) = s.saved.items.iter_mut().find(|i| i.id == id) {
                i.status = back;
            }
        });
    }

    async fn api_problem(&self, id: &str, back: Status, e: api::Error) {
        let hold = match e {
            api::Error::SignedOut => Hold::SignedOut,
            api::Error::PlanNeeded => Hold::PlanNeeded,
            api::Error::StorageFull => Hold::StorageFull,
            api::Error::Refused(reason) => {
                // A suspended account, for example.
                return self.fail(id, Error::new(ErrorKind::Video, &reason, &reason));
            }
            api::Error::Unavailable(_) | api::Error::Cancelled => Hold::Offline,
        };
        let offline = hold == Hold::Offline;
        self.hold(id, back, hold);
        if offline {
            self.rest(Duration::from_secs(15)).await;
        }
    }

    fn fail(&self, id: &str, error: Error) {
        self.update(id, |i| {
            i.status = Status::Failed;
            i.error = Some(error);
        });
        self.count(false);
    }

    fn count(&self, imported: bool) {
        let mut tally = self.tally.lock().unwrap();
        if imported {
            tally.0 += 1;
        } else {
            tally.1 += 1;
        }
        let open = self.lock().saved.items.iter().any(|i| !matches!(i.status, Status::Done | Status::Failed));
        if !open {
            let (done, failed) = std::mem::take(&mut *tally);
            drop(tally);
            (self.tell)(Notice::Finished(done, failed));
        }
    }

    /// A break that ends early when the customer does something.
    async fn rest(&self, time: Duration) {
        tokio::select! {
            () = tokio::time::sleep(time) => {}
            () = self.wake.notified() => {}
        }
    }

    /// Ends holds by itself: when the time is up, or when the customer made
    /// space or renewed the plan.
    async fn watch_account(self: Arc<Self>) {
        let mut checked = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let (hold, api) = {
                let s = self.lock();
                (s.hold.clone(), s.api.clone())
            };
            let solved = match hold {
                Some(Hold::SlowDown { until }) => {
                    SystemTime::now().duration_since(UNIX_EPOCH).is_ok_and(|now| now.as_millis() as u64 >= until)
                }
                Some(Hold::DiskFull { need }) => free_space(&self.work).is_some_and(|free| free >= need),
                Some(Hold::StorageFull | Hold::PlanNeeded) if checked.elapsed() > RECHECK => {
                    checked = Instant::now();
                    let account = match api {
                        Some(api) => api.account().await.ok(),
                        None => None,
                    };
                    let before = self.lock().account.clone();
                    match (account, before) {
                        (Some(now), Some(before)) => {
                            let better = now.paid() && (!before.paid() || now.free() > before.free());
                            self.change(|s| s.account = Some(now));
                            better
                        }
                        _ => false,
                    }
                }
                _ => false,
            };
            if solved {
                self.change(|s| {
                    if s.hold == hold {
                        s.hold = None;
                    }
                });
            }
        }
    }

    /// Leftovers of videos that are no longer in the list.
    fn clean_work_dir(&self) {
        let _ = std::fs::create_dir_all(&self.work);
        let open: Vec<String> =
            self.lock().saved.items.iter().filter(|i| !matches!(i.status, Status::Done | Status::Failed)).map(|i| i.id.clone()).collect();
        for entry in std::fs::read_dir(&self.work).into_iter().flatten().flatten() {
            if !open.iter().any(|id| *id == entry.file_name().to_string_lossy()) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}

enum Stop {
    Cancelled,
    Hold(Hold),
    YouTube(Error),
    Api(api::Error),
}

fn restart(item: &mut Item) {
    item.status = Status::Waiting;
    item.error = None;
    item.tries = 0;
}

/// Written to a second file first, so a crash cannot leave half a list.
fn save(file: &Path, saved: &Saved) -> std::io::Result<()> {
    let new = file.with_extension("new");
    std::fs::write(&new, serde_json::to_vec(saved)?)?;
    std::fs::rename(new, file)
}

/// yt-dlp was stopped a moment ago and Windows may still hold its files.
async fn remove_dir(dir: &Path) {
    for _ in 0..10 {
        if tokio::fs::remove_dir_all(dir).await.is_ok() || !dir.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

fn file_name(item: &Item) -> String {
    let title: String = item.title.chars().map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).take(150).collect();
    let ext = item.file.as_deref().and_then(Path::extension).and_then(|e| e.to_str()).unwrap_or("mp4");
    format!("{} [{}].{ext}", title.trim(), item.id)
}
