//! One-click sign-in: the website sends an API key to this app.
//!
//! The app listens on a local port and opens `/connect-app` on the site with a
//! one-time public key. When the customer clicks Connect there, the site
//! creates an API key, encrypts it for that public key and redirects the
//! browser to the local port. The browser history therefore never holds a
//! usable key, and a page that copies the link cannot read the answer.
//!
//! ECDH P-256, HKDF-SHA256 (salt = state, info = INFO), AES-256-GCM. The other
//! half is `src/lib/connectApp.ts` in the frontend.

use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::{aead, agreement, hkdf, rand};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

const INFO: &[u8] = b"alwayson-importer-key";
const TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub struct Request {
    listener: TcpListener,
    private: agreement::EphemeralPrivateKey,
    state: String,
    site: String,
    /// The page to open in the browser.
    pub url: String,
}

impl Request {
    pub async fn new(site: &str, device: &str) -> Result<Self, String> {
        let fail = |e: &dyn std::fmt::Display| format!("Could not start the sign-in: {e}");
        let rng = rand::SystemRandom::new();
        let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).map_err(|e| fail(&e))?;
        let public = private.compute_public_key().map_err(|e| fail(&e))?;
        let state = uuid::Uuid::new_v4().simple().to_string();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| fail(&e))?;
        let port = listener.local_addr().map_err(|e| fail(&e))?.port();
        let url = Url::parse_with_params(
            &format!("{site}/connect-app"),
            [("port", port.to_string().as_str()), ("state", &state), ("key", &B64.encode(public.as_ref())), ("device", device)],
        )
        .map_err(|e| fail(&e))?;
        Ok(Self { listener, private, state, site: site.to_string(), url: url.into() })
    }

    /// Waits for the browser to come back. Ok(None): the customer declined.
    pub async fn wait(self) -> Result<Option<String>, String> {
        let query = tokio::time::timeout(TIMEOUT, self.answer())
            .await
            .map_err(|_| "The sign-in took too long. Please try again.".to_string())?;
        let get = |name: &str| query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        if get("denied").is_some() {
            return Ok(None);
        }
        let bytes = |name: &str| get(name).and_then(|v| B64.decode(v).ok());
        let (Some(peer), Some(iv), Some(data)) = (bytes("key"), bytes("iv"), bytes("data")) else {
            return Err("The website sent an incomplete answer. Please try again.".into());
        };
        open(self.private, &self.state, &peer, &iv, data)
            .map(Some)
            .ok_or_else(|| "The answer from the website could not be read. Please try again.".into())
    }

    /// The first request that carries our state. Anything else (favicon,
    /// another program poking at the port) is refused.
    async fn answer(&self) -> Vec<(String, String)> {
        loop {
            let Ok((mut stream, _)) = self.listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            };
            // A connection that sends nothing must not block the real one.
            let Ok(Some(path)) = tokio::time::timeout(Duration::from_secs(5), request_path(&mut stream)).await else {
                continue;
            };
            let query: Vec<(String, String)> = Url::parse(&format!("http://127.0.0.1{path}"))
                .map(|u| u.query_pairs().into_owned().collect())
                .unwrap_or_default();
            if !query.iter().any(|(k, v)| k == "state" && *v == self.state) {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                continue;
            }
            // Back to the site, which also takes the answer out of the address bar.
            let done = if query.iter().any(|(k, _)| k == "denied") { "denied" } else { "ok" };
            let reply = format!(
                "HTTP/1.1 303 See Other\r\nLocation: {}/connect-app?done={done}\r\nCache-Control: no-store\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                self.site
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
            return query;
        }
    }
}

async fn request_path(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 || head.len() > 32 * 1024 {
            return None;
        }
        head.extend_from_slice(&buf[..n]);
    }
    let head = String::from_utf8_lossy(&head);
    let mut line = head.lines().next()?.split(' ');
    (line.next() == Some("GET")).then_some(())?;
    line.next().map(str::to_string)
}

fn open(private: agreement::EphemeralPrivateKey, state: &str, peer: &[u8], iv: &[u8], mut data: Vec<u8>) -> Option<String> {
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, peer);
    let key = agreement::agree_ephemeral(private, &peer, |shared| derive(shared, state)).ok()??;
    let nonce = aead::Nonce::try_assume_unique_for_key(iv).ok()?;
    let plain = aead::LessSafeKey::new(key).open_in_place(nonce, aead::Aad::empty(), &mut data).ok()?;
    String::from_utf8(plain.to_vec()).ok()
}

fn derive(shared: &[u8], state: &str) -> Option<aead::UnboundKey> {
    let secret = hkdf::Salt::new(hkdf::HKDF_SHA256, state.as_bytes()).extract(shared);
    let key = secret.expand(&[INFO], &aead::AES_256_GCM).ok()?;
    Some(key.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param(url: &str, name: &str) -> String {
        Url::parse(url).unwrap().query_pairs().find(|(k, _)| k == name).unwrap().1.into_owned()
    }

    async fn get(port: &str, path: &str) -> String {
        let mut s = TcpStream::connect(format!("127.0.0.1:{port}")).await.unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    /// What the website does.
    fn seal(url: &str, secret: &str) -> String {
        let rng = rand::SystemRandom::new();
        let state = param(url, "state");
        let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let public = B64.encode(private.compute_public_key().unwrap().as_ref());
        let app = B64.decode(param(url, "key")).unwrap();
        let key = agreement::agree_ephemeral(private, &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, app), |s| derive(s, &state))
            .unwrap()
            .unwrap();
        let mut data = secret.as_bytes().to_vec();
        let iv = [7u8; 12];
        aead::LessSafeKey::new(key)
            .seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(iv), aead::Aad::empty(), &mut data)
            .unwrap();
        format!("/connected?state={state}&key={public}&iv={}&data={}", B64.encode(iv), B64.encode(data))
    }

    #[tokio::test]
    async fn receives_the_key_and_ignores_strangers() {
        let request = Request::new("https://site.example", "My PC & Co").await.unwrap();
        let (url, port) = (request.url.clone(), param(&request.url, "port"));
        assert_eq!(param(&url, "device"), "My PC & Co");
        let path = seal(&url, "user.secret");
        let app = tokio::spawn(request.wait());

        // A silent connection and a wrong state change nothing.
        let _silent = TcpStream::connect(format!("127.0.0.1:{port}")).await.unwrap();
        assert!(get(&port, "/connected?state=wrong&denied=1").await.starts_with("HTTP/1.1 404"));
        let reply = get(&port, &path).await;
        assert!(reply.contains("Location: https://site.example/connect-app?done=ok"), "{reply}");
        assert_eq!(app.await.unwrap().unwrap().as_deref(), Some("user.secret"));
    }

    #[tokio::test]
    async fn declined_or_tampered() {
        let request = Request::new("https://site.example", "PC").await.unwrap();
        let (port, state) = (param(&request.url, "port"), param(&request.url, "state"));
        let app = tokio::spawn(request.wait());
        get(&port, &format!("/connected?state={state}&denied=1")).await;
        assert_eq!(app.await.unwrap(), Ok(None));

        let request = Request::new("https://site.example", "PC").await.unwrap();
        let port = param(&request.url, "port");
        let path = seal(&request.url, "user.secret").replace("&iv=Bw", "&iv=CA");
        let app = tokio::spawn(request.wait());
        get(&port, &path).await;
        assert!(app.await.unwrap().is_err());
    }
}
