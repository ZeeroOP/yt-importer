mod api;
mod connect;
mod links;
mod process;
mod queue;
mod system;
mod tools;
mod updates;
mod ytdlp;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
#[cfg(not(target_os = "linux"))]
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, TrayIconBuilder, TrayIconEvent},
};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
use tokio_util::sync::CancellationToken;

use api::Api;
use queue::{Notice, Queue, Snapshot};
use updates::Updates;
use ytdlp::{Listing, Quality, Video, YtDlp};

const SITE: &str = "https://alwayson.gg";
const API: &str = "https://api.alwayson.gg";
/// How often to look for a newer yt-dlp while the app stays open.
const TOOLS_CHECK: Duration = Duration::from_secs(3 * 60 * 60);

struct App {
    queue: Arc<Queue>,
    site: String,
    api: String,
    keys: system::KeyStore,
    connecting: Mutex<CancellationToken>,
}

type Shared<'a> = State<'a, Arc<App>>;

/// For developers: use another server, for example dev.alwayson.gg.
fn setting(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into()).trim_end_matches('/').to_string()
}

impl App {
    fn key(&self) -> Option<String> {
        self.keys.get()
    }

    fn store_key(&self, key: Option<&str>) -> Result<(), String> {
        self.keys.set(key)
    }

    /// Checks a key with the server and starts using it.
    async fn use_key(&self, key: &str) -> Result<(), String> {
        let api = Api::new(&self.api, key.trim());
        let account = api.account().await.map_err(|e| match e {
            api::Error::SignedOut => "This key doesn't work. Please copy it again.".to_string(),
            api::Error::Refused(reason) => reason,
            _ => "AlwaysOn can't be reached right now. Please check your internet connection.".to_string(),
        })?;
        self.store_key(Some(key.trim()))?;
        self.queue.sign_in(api, Some(account));
        Ok(())
    }
}

#[derive(Serialize)]
struct Start {
    state: Snapshot,
    site: String,
    app_version: String,
    downloader_version: String,
    update: updates::Status,
}

#[tauri::command]
fn start(app: AppHandle, state: Shared, updates: State<Arc<Updates>>) -> Start {
    Start {
        state: state.queue.snapshot(),
        site: state.site.clone(),
        app_version: app.package_info().version.to_string(),
        downloader_version: state.queue.ytdlp().tools.version(),
        update: updates.status(),
    }
}

/// Opens the browser and waits until the customer clicked Connect there.
/// Ok(false): declined or cancelled.
#[tauri::command]
async fn connect(app: AppHandle, state: Shared<'_>) -> Result<bool, String> {
    let token = CancellationToken::new();
    std::mem::replace(&mut *state.connecting.lock().unwrap(), token.clone()).cancel();
    let device = system::computer_name();
    let request = connect::Request::new(&state.site, &device).await?;
    open_url(&app, &request.url)?;
    let key = tokio::select! {
        key = request.wait() => key?,
        () = token.cancelled() => None,
    };
    let Some(key) = key else { return Ok(false) };
    let result = state.use_key(&key).await;
    show(&app);
    result.map(|()| true)
}

#[tauri::command]
fn cancel_connect(state: Shared) {
    state.connecting.lock().unwrap().cancel();
}

#[tauri::command]
async fn connect_with_key(state: Shared<'_>, key: String) -> Result<(), String> {
    state.use_key(&key).await
}

#[tauri::command]
fn disconnect(state: Shared) -> Result<(), String> {
    state.queue.sign_out();
    state.store_key(None)
}

#[derive(Serialize)]
struct Found {
    #[serde(flatten)]
    listing: Listing,
    /// Videos imported from this computer before.
    imported: Vec<String>,
    /// A channel only shows its public videos.
    channel: bool,
}

#[tauri::command]
async fn look_up(state: Shared<'_>, text: String, playlists: Vec<String>) -> Result<Found, String> {
    let links = if playlists.is_empty() { links::parse(&text) } else { playlists.into_iter().map(|id| links::Link::Playlist { id }).collect() };
    let ytdlp = state.queue.ytdlp();
    ytdlp.tools.settled(Duration::from_secs(120)).await;
    let mut result = ytdlp.look_up(&links).await;
    // An outdated yt-dlp finds nothing. Update and try once more.
    let empty = |r: &Result<Listing, ytdlp::Error>| r.as_ref().is_ok_and(|l| l.videos.is_empty());
    if !links.iter().all(|l| matches!(l, links::Link::Other { .. })) && empty(&result) && ytdlp.tools.update().await == Ok(true) {
        result = ytdlp.look_up(&links).await;
    }
    let listing = result.map_err(|e| e.message)?;
    let channel = links.iter().any(|l| matches!(l, links::Link::Channel { .. }));
    let imported = listing.videos.iter().map(|v| v.id.clone()).filter(|id| state.queue.imported_before(id)).collect();
    Ok(Found { listing, imported, channel })
}

#[tauri::command]
fn count_links(text: String) -> links::Count {
    links::count(&text)
}

#[tauri::command]
fn add(state: Shared, videos: Vec<Video>, quality: Quality) {
    state.queue.add(videos, quality);
}

#[tauri::command]
fn pause(state: Shared) {
    state.queue.pause();
}

#[tauri::command]
fn resume(state: Shared) {
    state.queue.resume();
}

#[tauri::command]
fn retry(state: Shared, id: Option<String>) {
    state.queue.retry(id.as_deref());
}

#[tauri::command]
fn remove(state: Shared, id: String) {
    state.queue.remove(&id);
}

#[tauri::command]
fn clear_finished(state: Shared) {
    state.queue.clear_finished();
}

/// Opens a page of the AlwaysOn site. The window cannot open anything else.
#[tauri::command]
fn open_site(app: AppHandle, state: Shared, path: String) -> Result<(), String> {
    let path = path.trim_start_matches('/');
    open_url(&app, &format!("{}/{path}", state.site))
}

/// Where channel owners find their unlisted videos.
#[tauri::command]
fn open_studio(app: AppHandle) -> Result<(), String> {
    open_url(&app, "https://studio.youtube.com")
}

fn open_url(app: &AppHandle, url: &str) -> Result<(), String> {
    // tests/app.mjs reads the link instead of opening a real browser.
    if let Ok(file) = std::env::var("ALWAYSON_LINK_FILE") {
        return std::fs::write(file, url).map_err(|e| e.to_string());
    }
    #[cfg(target_os = "linux")]
    if process::command("xdg-open").as_std_mut().arg(url).current_dir("/").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok() {
        return Ok(());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| format!("Your browser couldn't be opened: {e}"))
}

#[tauri::command]
async fn install_update(app: AppHandle, updates: State<'_, Arc<Updates>>) -> Result<(), String> {
    updates.install(&app).await
}

#[tauri::command]
fn hide(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        // Many Linux desktops show no tray icons, so nothing would be left to click.
        let _ = if cfg!(target_os = "linux") { window.minimize() } else { window.hide() };
    }
    if let Some(tray) = app.tray_by_id("tray") {
        let _ = tray.set_visible(true);
    }
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    if let Some(tray) = app.tray_by_id("tray") {
        let _ = tray.set_visible(false);
    }
}

fn plural(n: usize) -> String {
    format!("{n} video{}", if n == 1 { "" } else { "s" })
}

fn on_notice(app: &AppHandle, notice: Notice) {
    match notice {
        // Many changes can come at once. The window asks for the state itself.
        Notice::Changed => drop(app.emit("changed", ())),
        Notice::Progress(p) => drop(app.emit("progress", p)),
        Notice::Finished(done, failed) => {
            let window = app.get_webview_window("main");
            let seen = window.is_some_and(|w| w.is_focused().unwrap_or(false));
            if !seen && done + failed > 0 {
                let body = match (done, failed) {
                    (0, f) => format!("{} couldn't be imported.", plural(f)),
                    (d, 0) => format!("{} imported to your AlwaysOn library.", plural(d)),
                    (d, f) => format!("{} imported, {f} couldn't be.", plural(d)),
                };
                let _ = app.notification().builder().title("Import finished").body(body).show();
            }
        }
    }
}

#[tauri::command]
fn state(state: Shared) -> Snapshot {
    state.queue.snapshot()
}

/// The programs in the app folder. `tauri dev` runs from the source folder.
fn tools_dir(app: &tauri::App) -> PathBuf {
    let shipped = app.path().resource_dir().map(|d| d.join("tools")).unwrap_or_default();
    if shipped.is_dir() { shipped } else { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools") }
}

pub fn run() {
    // The faster way to draw leaves the window empty with some graphics
    // drivers. This app has nothing that needs it.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // No other thread is running yet.
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }
    tauri::Builder::default()
        // First: a second start only shows the window that is already open.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            start, state, connect, cancel_connect, connect_with_key, disconnect, look_up, count_links, add, pause, resume, retry, remove, clear_finished,
            open_site, open_studio, install_update, hide, quit
        ])
        .setup(|app| {
            let site = setting("ALWAYSON_SITE", SITE);
            let dir = match std::env::var("ALWAYSON_DATA_DIR") {
                Ok(dir) if !dir.is_empty() => PathBuf::from(dir),
                _ => app.path().app_local_data_dir()?,
            };
            std::fs::create_dir_all(&dir)?;

            let tools = Arc::new(tools::Tools::new(tools_dir(app), dir.join("yt-dlp")));
            let ytdlp = YtDlp { tools: tools.clone(), cache: dir.join("cache") };
            let handle = app.handle().clone();
            // `tokio::spawn` needs the runtime that Tauri runs.
            let runtime = tauri::async_runtime::handle();
            let _guard = runtime.inner().enter();
            let queue = Queue::load(&dir, ytdlp, move |notice| on_notice(&handle, notice));
            let shared = Arc::new(App {
                queue: queue.clone(),
                keys: system::KeyStore::new(&dir, (site != SITE).then_some(site.as_str())),
                site,
                api: setting("ALWAYSON_API", API),
                connecting: Default::default(),
            });
            if let Some(key) = shared.key() {
                queue.sign_in(Api::new(&shared.api, &key), None);
            }
            app.manage(shared.clone());
            let updates = Arc::new(Updates::new(&dir));
            app.manage(updates.clone());

            // Shown only while the window is hidden.
            #[cfg(not(target_os = "linux"))]
            {
                let menu = Menu::with_items(
                    app,
                    &[&MenuItem::with_id(app, "open", "Open", true, None::<&str>)?, &MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?],
                )?;
                let mut tray = TrayIconBuilder::with_id("tray")
                    .tooltip("AlwaysOn Importer")
                    .menu(&menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| if event.id() == "quit" { app.exit(0) } else { show(app) })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click { button: MouseButton::Left, .. } = event {
                            show(tray.app_handle());
                        }
                    });
                if let Some(icon) = app.default_window_icon() {
                    tray = tray.icon(icon.clone());
                }
                tray.build(app)?.set_visible(false)?;
            }

            let app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let checks = async {
                    loop {
                        match tools.update().await {
                            Ok(true) => {
                                queue.downloader_updated();
                                let _ = app.emit("downloader", tools.version());
                            }
                            Ok(false) => {}
                            Err(e) => eprintln!("yt-dlp update: {e}"),
                        }
                        tokio::time::sleep(TOOLS_CHECK).await;
                    }
                };
                // A new version of the app goes first: it restarts the app, and
                // nothing has been started yet that would be interrupted.
                updates.at_start(&app).await;
                queue.start();
                if let Some(key) = shared.key() {
                    // Shows the name and storage. A revoked key shows up here.
                    let api = Api::new(&shared.api, &key);
                    match api.account().await {
                        Ok(account) => queue.sign_in(api, Some(account)),
                        Err(api::Error::SignedOut) => {
                            queue.sign_out();
                            let _ = shared.store_key(None);
                        }
                        Err(_) => {}
                    }
                }
                tokio::join!(checks, updates.keep_checking(&app));
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing while something runs asks first, in the window.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.state::<Arc<App>>().queue.busy()
            {
                api.prevent_close();
                let _ = window.emit("close-requested", ());
            }
        })
        .build(tauri::generate_context!())
        .expect("the app could not be started")
        .run(|_app, _event| {
            // A click on the Dock icon while the window is hidden.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                show(_app);
            }
        });
}
