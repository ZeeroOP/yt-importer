//! The AlwaysOn API: account, and the resumable upload
//! (backend `internal/api/upload_resumable.go`).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use reqwest::{Method, RequestBuilder, StatusCode};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;

/// No progress for this long: the connection is taken to be dead.
const STALL: Duration = Duration::from_secs(60);
/// Finishing includes a check of the whole file on the server.
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// No answer, or a problem on the server that may pass.
    Unavailable(String),
    /// The key was revoked.
    SignedOut,
    /// The account has no active plan.
    PlanNeeded,
    StorageFull,
    /// Refused for good, with the reason.
    Refused(String),
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Account {
    pub username: String,
    #[serde(default)]
    pub tier: String,
    pub storage_used_bytes: u64,
    pub storage_limit_bytes: u64,
}

impl Account {
    pub fn free(&self) -> u64 {
        self.storage_limit_bytes.saturating_sub(self.storage_used_bytes)
    }

    pub fn paid(&self) -> bool {
        !matches!(self.tier.to_ascii_lowercase().as_str(), "" | "basic")
    }
}

pub struct Upload<'a> {
    pub path: &'a Path,
    pub title: &'a str,
    pub file_name: &'a str,
    /// Finds an interrupted upload again. Unique per downloaded file.
    pub fingerprint: &'a str,
}

#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    base: String,
    key: String,
}

#[derive(Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    message: String,
    data: Option<T>,
}

#[derive(Deserialize)]
struct State {
    upload_id: String,
    offset: u64,
    chunk_size: u64,
}

/// An answer other than 200.
struct Failure {
    status: Option<StatusCode>,
    message: String,
}

impl Failure {
    fn is(&self, status: StatusCode) -> bool {
        self.status == Some(status)
    }

    /// What it means, or None when trying again makes sense.
    fn fatal(&self) -> Option<Error> {
        let status = self.status?;
        match status {
            StatusCode::UNAUTHORIZED => Some(Error::SignedOut),
            // Both "no plan" and "storage full" are 402.
            StatusCode::PAYMENT_REQUIRED if self.message.to_ascii_lowercase().contains("subscription") => Some(Error::PlanNeeded),
            StatusCode::PAYMENT_REQUIRED => Some(Error::StorageFull),
            StatusCode::REQUEST_TIMEOUT | StatusCode::CONFLICT | StatusCode::TOO_MANY_REQUESTS => None,
            s if s.is_client_error() => Some(Error::Refused(self.message.clone())),
            _ => None,
        }
    }

    fn error(&self) -> Error {
        self.fatal().unwrap_or_else(|| Error::Unavailable(self.message.clone()))
    }
}

impl Api {
    pub fn new(base: &str, key: &str) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("AlwaysOn-Importer/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        Self { http, base: base.to_string(), key: key.to_string() }
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http.request(method, format!("{}/api{path}", self.base)).header("X-API-Key", &self.key)
    }

    async fn send<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T, Failure> {
        let lost = |e: reqwest::Error| Failure { status: None, message: e.without_url().to_string() };
        let response = request.send().await.map_err(lost)?;
        let status = response.status();
        let body = response.bytes().await.map_err(lost)?;
        // Proxies answer with HTML.
        let envelope: Option<Envelope<T>> = serde_json::from_slice(&body).ok();
        match envelope {
            Some(Envelope { data: Some(data), .. }) if status.is_success() => Ok(data),
            Some(e) if !e.message.is_empty() => Err(Failure { status: Some(status), message: e.message }),
            _ => {
                // An error whose data has another shape still has a message.
                let message = serde_json::from_slice::<Envelope<serde_json::Value>>(&body).ok().map(|e| e.message).filter(|m| !m.is_empty());
                Err(Failure { status: Some(status), message: message.unwrap_or_else(|| format!("The server answered with {status}")) })
            }
        }
    }

    pub async fn account(&self) -> Result<Account, Error> {
        self.send(self.request(Method::GET, "/user/me").timeout(Duration::from_secs(30))).await.map_err(|f| f.error())
    }

    /// Uploads a file, carrying on after every kind of interruption. Only
    /// returns when it is finished, cancelled or cannot succeed.
    /// `progress` gets the bytes sent, `retrying` whether it waits for the
    /// connection.
    pub async fn upload(
        &self,
        file: Upload<'_>,
        cancel: &CancellationToken,
        progress: impl Fn(u64) + Send + Sync,
        retrying: impl Fn(bool) + Send + Sync,
    ) -> Result<(), Error> {
        tokio::select! {
            r = self.upload_inner(&file, &progress, &retrying) => r,
            () = cancel.cancelled() => Err(Error::Cancelled),
        }
    }

    async fn upload_inner(&self, file: &Upload<'_>, progress: &(impl Fn(u64) + Sync), retrying: &(impl Fn(bool) + Sync)) -> Result<(), Error> {
        let unreadable = |e: std::io::Error| Error::Refused(format!("The downloaded file could not be read: {e}"));
        let size = tokio::fs::metadata(file.path).await.map_err(unreadable)?.len();
        let mut failures = 0u32;

        // Waits before the next try, or gives up when trying cannot help.
        macro_rules! recover {
            ($failure:expr) => {{
                let failure: Failure = $failure;
                if let Some(fatal) = failure.fatal() {
                    return Err(fatal);
                }
                failures += 1;
                retrying(true);
                tokio::time::sleep(backoff(failures)).await;
            }};
        }

        let body = serde_json::json!({ "file_name": file.file_name, "size": size, "title": file.title, "fingerprint": file.fingerprint });
        // Twice: once more if the server dropped the upload after 24 idle hours.
        for _ in 0..3 {
            let state: State = loop {
                let request = self.request(Method::POST, "/media/uploads").json(&body).timeout(STALL);
                match self.send(request).await {
                    Ok(state) => break state,
                    Err(f) => recover!(f),
                }
            };
            let id = state.upload_id;
            let mut offset = state.offset;
            let mut gone = false;
            failures = 0;
            retrying(false);
            progress(offset);

            while offset < size && !gone {
                let from = offset;
                let length = state.chunk_size.clamp(1, 64 << 20).min(size - from);
                match self.chunk(&id, file.path, from, length, progress).await? {
                    Ok(state) => offset = state.offset,
                    Err(failure) => {
                        gone = failure.is(StatusCode::NOT_FOUND);
                        let mut failure = failure;
                        while !gone {
                            recover!(failure);
                            match self.send::<State>(self.request(Method::GET, &format!("/media/uploads/{id}")).timeout(STALL)).await {
                                Ok(state) => {
                                    offset = state.offset;
                                    break;
                                }
                                Err(f) => {
                                    gone = f.is(StatusCode::NOT_FOUND);
                                    failure = f;
                                }
                            }
                        }
                    }
                }
                progress(offset);
                if offset > from {
                    failures = 0;
                    retrying(false);
                }
            }

            while !gone {
                let request = self.request(Method::POST, &format!("/media/uploads/{id}/complete")).timeout(COMPLETE_TIMEOUT);
                match self.send::<serde_json::Value>(request).await {
                    Ok(_) => {
                        retrying(false);
                        return Ok(());
                    }
                    Err(f) if f.is(StatusCode::NOT_FOUND) => gone = true,
                    Err(f) => recover!(f),
                }
            }
        }
        Err(Error::Refused("The upload expired on the server. Please try again.".into()))
    }

    async fn chunk(&self, id: &str, path: &Path, from: u64, length: u64, progress: &(impl Fn(u64) + Sync)) -> Result<Result<State, Failure>, Error> {
        let unreadable = |e: std::io::Error| Error::Refused(format!("The downloaded file could not be read: {e}"));
        let mut file = tokio::fs::File::open(path).await.map_err(unreadable)?;
        file.seek(std::io::SeekFrom::Start(from)).await.map_err(unreadable)?;

        let sent = Arc::new(AtomicU64::new(0));
        let counter = sent.clone();
        let body = futures_util::stream::try_unfold((file.take(length), counter), |(mut file, counter)| async move {
            let mut buf = vec![0u8; 128 * 1024];
            let n = file.read(&mut buf).await?;
            if n == 0 {
                return Ok::<_, std::io::Error>(None);
            }
            buf.truncate(n);
            counter.fetch_add(n as u64, Ordering::Relaxed);
            Ok(Some((buf, (file, counter))))
        });
        let request = self
            .request(Method::PATCH, &format!("/media/uploads/{id}"))
            .query(&[("offset", from)])
            .header("Content-Type", "application/octet-stream")
            .header("Content-Length", length)
            .body(reqwest::Body::wrap_stream(body));

        let send = self.send(request);
        tokio::pin!(send);
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        let (mut last, mut moved) = (0, tokio::time::Instant::now());
        loop {
            tokio::select! {
                result = &mut send => return Ok(result),
                _ = tick.tick() => {
                    let now = sent.load(Ordering::Relaxed);
                    if now != last {
                        (last, moved) = (now, tokio::time::Instant::now());
                        progress(from + now);
                    } else if moved.elapsed() > STALL {
                        return Ok(Err(Failure { status: None, message: "The connection stopped responding".into() }));
                    }
                }
            }
        }
    }

    /// Deletes an unfinished upload. Best effort: the server drops it after a
    /// day anyway.
    pub async fn discard(&self, file: Upload<'_>, size: u64) {
        let body = serde_json::json!({ "file_name": file.file_name, "size": size, "title": file.title, "fingerprint": file.fingerprint });
        let request = self.request(Method::POST, "/media/uploads").json(&body).timeout(STALL);
        if let Ok(state) = self.send::<State>(request).await {
            let _ = self.request(Method::DELETE, &format!("/media/uploads/{}", state.upload_id)).timeout(STALL).send().await;
        }
    }
}

fn backoff(failures: u32) -> Duration {
    if cfg!(test) {
        return Duration::from_millis(10);
    }
    Duration::from_secs(1 << failures.saturating_sub(1).min(5)).min(Duration::from_secs(30))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};

    /// A server with the contract of upload_resumable.go. `script` can answer
    /// a request itself: (status, body, bytes of the chunk to keep).
    struct Server {
        base: String,
        file: Arc<Mutex<Vec<u8>>>,
        log: Arc<Mutex<Vec<String>>>,
    }

    type Script = dyn FnMut(&str, usize) -> Option<(u16, &'static str, usize)> + Send;

    async fn server(size: usize, mut script: Box<Script>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (file, log) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
        let (f, l) = (file.clone(), log.clone());
        tokio::spawn(async move {
            let mut n = 0;
            loop {
                let (mut s, _) = listener.accept().await.unwrap();
                let Some((line, body)) = read(&mut s).await else { continue };
                n += 1;
                l.lock().unwrap().push(line.clone());
                let state = |len: usize| format!(r#"{{"message":"ok","data":{{"upload_id":"u1","offset":{len},"size":{size},"chunk_size":1000}}}}"#);
                let (status, reply) = match script(&line, n) {
                    Some((status, reply, keep)) => {
                        f.lock().unwrap().extend_from_slice(&body[..keep.min(body.len())]);
                        (status, reply.to_string())
                    }
                    None if line.starts_with("PATCH") => {
                        let mut file = f.lock().unwrap();
                        if line.contains(&format!("offset={} ", file.len())) {
                            file.extend_from_slice(&body);
                            (200, state(file.len()))
                        } else {
                            (409, state(file.len()))
                        }
                    }
                    None if line.contains("/complete") => (200, r#"{"message":"ok","data":{"media_id":"u1","status":"pending"}}"#.into()),
                    None => (200, state(f.lock().unwrap().len())),
                };
                if status == 0 {
                    continue; // drop the connection
                }
                let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
                let _ = s.write_all(head.as_bytes()).await;
                let _ = s.shutdown().await;
            }
        });
        Server { base, file, log }
    }

    async fn read(s: &mut TcpStream) -> Option<(String, Vec<u8>)> {
        let mut data = Vec::new();
        let mut buf = vec![0u8; 8192];
        loop {
            if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&data[..end]).to_lowercase();
                let length: usize = head.lines().find_map(|l| l.strip_prefix("content-length: ")).and_then(|v| v.parse().ok()).unwrap_or(0);
                assert!(head.contains("x-api-key: key"), "{head}");
                if data.len() >= end + 4 + length {
                    let line = String::from_utf8_lossy(&data[..end]).lines().next()?.to_string();
                    return Some((line, data[end + 4..end + 4 + length].to_vec()));
                }
            }
            let n = s.read(&mut buf).await.ok()?;
            if n == 0 {
                return None;
            }
            data.extend_from_slice(&buf[..n]);
        }
    }

    async fn run(size: usize, script: Box<Script>) -> (Result<(), Error>, Server, Vec<u8>) {
        let content: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v.mp4");
        std::fs::write(&path, &content).unwrap();
        let server = server(size, script).await;
        let file = Upload { path: &path, title: "T", file_name: "T.mp4", fingerprint: "f" };
        let result = Api::new(&server.base, "key").upload(file, &CancellationToken::new(), |_| {}, |_| {}).await;
        (result, server, content)
    }

    #[tokio::test]
    async fn uploads_in_chunks() {
        let (result, server, content) = run(3500, Box::new(|_, _| None)).await;
        assert_eq!(result, Ok(()));
        assert_eq!(*server.file.lock().unwrap(), content);
        assert_eq!(server.log.lock().unwrap().iter().filter(|l| l.starts_with("PATCH")).count(), 4);
    }

    #[tokio::test]
    async fn survives_every_interruption() {
        let script = |line: &str, n: usize| match n {
            1 => Some((0, "", 0)),                                       // no connection
            2 => Some((429, r#"{"message":"slow down"}"#, 0)),            // too many uploads
            4 => Some((0, "", 300)),                                     // cut off in the middle of a chunk
            5 => Some((502, "<html>bad gateway</html>", 0)),              // proxy, on the status request
            _ if n == 9 && line.contains("PATCH") => Some((500, r#"{"message":"disk"}"#, 0)),
            _ => None,
        };
        let (result, server, content) = run(3500, Box::new(script)).await;
        assert_eq!(result, Ok(()));
        assert_eq!(*server.file.lock().unwrap(), content);
    }

    #[tokio::test]
    async fn finish_is_retried() {
        let mut lost = 0;
        let script = move |line: &str, _: usize| {
            if line.contains("/complete") && lost < 2 {
                lost += 1;
                return Some((524, "timeout", 0));
            }
            None
        };
        assert_eq!(run(500, Box::new(script)).await.0, Ok(()));
    }

    #[tokio::test]
    async fn stops_when_retrying_cannot_help() {
        let at_start = |status, body: &'static str| Box::new(move |_: &str, _: usize| Some((status, body, 0)));
        for (status, body, want) in [
            (401, r#"{"message":"invalid API key"}"#, Error::SignedOut),
            (402, r#"{"message":"Active subscription required"}"#, Error::PlanNeeded),
            (402, r#"{"message":"storage quota exceeded. please upgrade your plan or delete some media"}"#, Error::StorageFull),
            (400, r#"{"message":"unsupported video format"}"#, Error::Refused("unsupported video format".into())),
        ] {
            assert_eq!(run(500, at_start(status, body)).await.0, Err(want));
        }
    }

    #[tokio::test]
    async fn an_expired_upload_starts_over() {
        let mut expired = false;
        let script = move |line: &str, _: usize| {
            if line.starts_with("PATCH") && !expired {
                expired = true;
                return Some((404, r#"{"message":"upload not found or expired"}"#, 0));
            }
            None
        };
        let (result, server, content) = run(1500, Box::new(script)).await;
        assert_eq!(result, Ok(()));
        assert_eq!(*server.file.lock().unwrap(), content);
    }
}
