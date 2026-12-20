//! A small Dropbox API v2 client (sync-design §2, phase 2): OAuth 2 PKCE with
//! a refresh token, and the few file calls sync needs. The app has App folder
//! access, so `/` is the app's folder (`Apps/DigitalkuFocusFlow`).
//!
//! Calls block; run them off the UI thread.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const AUTHORIZE: &str = "https://www.dropbox.com/oauth2/authorize";
const TOKEN: &str = "https://api.dropboxapi.com/oauth2/token";
const API: &str = "https://api.dropboxapi.com/2";
const CONTENT: &str = "https://content.dropboxapi.com/2";
/// Largest file read back; sync files are far smaller.
const MAX_BODY: u64 = 64 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum DropboxError {
    #[error("cannot reach Dropbox: {0}")]
    Network(String),
    /// The refresh token was revoked or the app was disconnected: sign in again.
    #[error("Dropbox needs you to sign in again")]
    SignIn,
    #[error("Dropbox is busy; try again in {0} seconds")]
    RateLimited(u64),
    #[error("Dropbox said {status}: {summary}")]
    Api { status: u16, summary: String },
    #[error("unexpected answer from Dropbox: {0}")]
    Unexpected(String),
    #[error("Dropbox access was not allowed")]
    Denied,
    #[error("signing in to Dropbox was cancelled or took too long")]
    Cancelled,
    #[error("port {0} on this computer is in use, so Dropbox cannot hand the sign-in back")]
    PortInUse(u16),
}

pub type Result<T> = std::result::Result<T, DropboxError>;

impl From<ureq::Error> for DropboxError {
    fn from(e: ureq::Error) -> Self {
        DropboxError::Network(e.to_string())
    }
}

/// What signing in gives.
#[derive(Debug, Clone)]
pub struct SignedIn {
    pub refresh_token: String,
    pub access_token: String,
    pub expires_in: u64,
    pub account_id: String,
}

/// One PKCE attempt: the secret verifier stays here, the challenge goes in
/// the URL, and `state` ties the answer to this attempt.
#[derive(Debug, Clone)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl Pkce {
    pub fn new() -> Self {
        let verifier = random_token(48);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        Self {
            verifier,
            challenge,
            state: random_token(16),
        }
    }

    /// The page where the user allows FocusFlow; Dropbox then sends the
    /// browser to `redirect` with `code` and `state`.
    pub fn authorize_url(&self, app_key: &str, redirect: &str) -> String {
        format!(
            "{AUTHORIZE}?client_id={}&response_type=code&code_challenge={}\
             &code_challenge_method=S256&token_access_type=offline&redirect_uri={}&state={}",
            encode(app_key),
            self.challenge,
            encode(redirect),
            self.state
        )
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

/// `n` random bytes as URL-safe text.
fn random_token(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).expect("the system has a random source");
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Percent-encode a query value.
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decode a percent-encoded query value (`+` is a space).
pub fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = |b: u8| (b as char).to_digit(16);
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(120)))
        .user_agent(concat!("FocusFlow/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Exchange the code from the redirect for tokens.
pub fn finish_sign_in(app_key: &str, code: &str, pkce: &Pkce, redirect: &str) -> Result<SignedIn> {
    let body = token_call(&[
        ("grant_type", "authorization_code"),
        ("code", code),
        ("client_id", app_key),
        ("code_verifier", &pkce.verifier),
        ("redirect_uri", redirect),
    ])?;
    let s = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| DropboxError::Unexpected(format!("no {k} in the token answer")))
    };
    Ok(SignedIn {
        refresh_token: s("refresh_token")?,
        access_token: s("access_token")?,
        expires_in: body.get("expires_in").and_then(Value::as_u64).unwrap_or(0),
        account_id: s("account_id").unwrap_or_default(),
    })
}

fn token_call(form: &[(&str, &str)]) -> Result<Value> {
    let mut resp = agent().post(TOKEN).send_form(form.iter().copied())?;
    let status = resp.status().as_u16();
    let body: Value = resp
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_json()
        .unwrap_or(Value::Null);
    match status {
        200 => Ok(body),
        400 | 401 if body.get("error").and_then(Value::as_str) == Some("invalid_grant") => {
            Err(DropboxError::SignIn)
        }
        _ => Err(DropboxError::Api {
            status,
            summary: body
                .get("error_description")
                .or_else(|| body.get("error"))
                .map(|v| v.to_string())
                .unwrap_or_default(),
        }),
    }
}

/// Wait for the browser to come back from Dropbox to
/// `http://localhost:{port}{path}` and return the `code` it carries. Gives up
/// when `cancel` is set or after `timeout`. Answers the browser with a short
/// page saying to go back to the app.
pub fn wait_for_code(
    port: u16,
    path: &str,
    state: &str,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<String> {
    use std::io::ErrorKind;
    let v4 = TcpListener::bind(("127.0.0.1", port)).map_err(|_| DropboxError::PortInUse(port))?;
    // `localhost` may resolve to IPv6 first; listen there too when possible.
    let v6 = TcpListener::bind(("::1", port)).ok();
    let listeners: Vec<&TcpListener> = std::iter::once(&v4).chain(v6.as_ref()).collect();
    for l in &listeners {
        l.set_nonblocking(true)
            .map_err(|e| DropboxError::Network(e.to_string()))?;
    }
    let until = Instant::now() + timeout;
    while Instant::now() < until && !cancel.load(Ordering::Relaxed) {
        let mut accepted = None;
        for l in &listeners {
            match l.accept() {
                Ok((stream, _)) => {
                    accepted = Some(stream);
                    break;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(DropboxError::Network(e.to_string())),
            }
        }
        let Some(mut stream) = accepted else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = [0u8; 8192];
        let n = stream.read(&mut buf).unwrap_or(0);
        let request = String::from_utf8_lossy(&buf[..n]);
        let target = request
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("GET "))
            .and_then(|l| l.split(' ').next())
            .unwrap_or_default();
        let (route, query) = target.split_once('?').unwrap_or((target, ""));
        if route != path {
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            continue;
        }
        let params: Vec<(String, String)> = query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .map(|(k, v)| (decode(k), decode(v)))
            .collect();
        let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let outcome = if get("state").as_deref() != Some(state) {
            Err(DropboxError::Unexpected(
                "the sign-in answer does not belong to this attempt".into(),
            ))
        } else if let Some(code) = get("code") {
            Ok(code)
        } else {
            Err(DropboxError::Denied)
        };
        let page = match &outcome {
            Ok(_) => {
                "FocusFlow is connected to Dropbox. You can close this tab and go back to FocusFlow."
            }
            Err(_) => {
                "FocusFlow was not connected to Dropbox. You can close this tab and go back to FocusFlow."
            }
        };
        let html = format!(
            "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>FocusFlow</title></head>\
             <body style=\"font-family:sans-serif;margin:4em\"><p>{page}</p></body></html>"
        );
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        return outcome;
    }
    Err(DropboxError::Cancelled)
}

/// A file or folder in a listing. Paths are relative to the app folder,
/// without the leading `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    File { path: String, content_hash: String },
    Folder { path: String },
    Deleted { path: String },
}

#[derive(Debug, Clone)]
pub struct Page {
    pub changes: Vec<Change>,
    pub cursor: String,
    pub has_more: bool,
}

/// Signed-in calls. Holds the refresh token and the current access token.
pub struct Client {
    agent: ureq::Agent,
    app_key: String,
    refresh_token: String,
    access: Option<(String, Instant)>,
}

impl Client {
    pub fn new(app_key: impl Into<String>, refresh_token: impl Into<String>) -> Self {
        Self {
            agent: agent(),
            app_key: app_key.into(),
            refresh_token: refresh_token.into(),
            access: None,
        }
    }

    /// Start with the access token that signing in gave.
    pub fn signed_in(app_key: impl Into<String>, s: &SignedIn) -> Self {
        let mut c = Self::new(app_key, s.refresh_token.clone());
        c.access = Some((
            s.access_token.clone(),
            Instant::now() + Duration::from_secs(s.expires_in.saturating_sub(60)),
        ));
        c
    }

    fn token(&mut self) -> Result<String> {
        if let Some((t, until)) = &self.access
            && Instant::now() < *until
        {
            return Ok(t.clone());
        }
        let body = token_call(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", &self.refresh_token),
            ("client_id", &self.app_key),
        ])?;
        let token = body
            .get("access_token")
            .and_then(Value::as_str)
            .ok_or_else(|| DropboxError::Unexpected("no access_token".into()))?
            .to_owned();
        let secs = body
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(3600);
        self.access = Some((
            token.clone(),
            Instant::now() + Duration::from_secs(secs.saturating_sub(60)),
        ));
        Ok(token)
    }

    /// Run a call, refreshing an expired token once.
    fn call(
        &mut self,
        send: impl Fn(
            &ureq::Agent,
            &str,
        ) -> std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<(ureq::http::Response<ureq::Body>, u16)> {
        for attempt in 0..2 {
            let token = self.token()?;
            let resp = send(&self.agent, &token)?;
            let status = resp.status().as_u16();
            if status == 401 && attempt == 0 {
                self.access = None;
                continue;
            }
            if status == 401 {
                return Err(DropboxError::SignIn);
            }
            if status == 429 {
                let secs = resp
                    .headers()
                    .get("Retry-After")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(5);
                return Err(DropboxError::RateLimited(secs));
            }
            return Ok((resp, status));
        }
        Err(DropboxError::SignIn)
    }

    /// A JSON call on api.dropboxapi.com. 409 answers come back as `Err` with
    /// their `error_summary`, e.g. `path/not_found/..`.
    fn rpc(&mut self, endpoint: &str, arg: &Value) -> Result<Value> {
        let url = format!("{API}/{endpoint}");
        let (mut resp, status) = self.call(|a, t| {
            a.post(&url)
                .header("Authorization", &format!("Bearer {t}"))
                .send_json(arg)
        })?;
        let body: Value = resp
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_json()
            .unwrap_or(Value::Null);
        if status == 200 {
            Ok(body)
        } else {
            Err(api_error(status, &body))
        }
    }

    /// End this sign-in on Dropbox's side (Disconnect).
    pub fn revoke(&mut self) -> Result<()> {
        self.rpc("auth/token/revoke", &Value::Null).map(|_| ())
    }

    /// The signed-in account's name and email, for the settings screen.
    pub fn account(&mut self) -> Result<(String, String)> {
        let v = self.rpc("users/get_current_account", &Value::Null)?;
        let name = v["name"]["display_name"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let email = v["email"].as_str().unwrap_or_default().to_owned();
        Ok((name, email))
    }

    /// Everything in the app folder (no cursor), or what changed since `cursor`.
    /// `Ok(None)` means the cursor is no longer valid: list from the start.
    pub fn list(&mut self, cursor: Option<&str>) -> Result<Option<Page>> {
        let result = match cursor {
            None => self.rpc(
                "files/list_folder",
                &json!({"path": "", "recursive": true, "include_deleted": false}),
            ),
            Some(c) => self.rpc("files/list_folder/continue", &json!({"cursor": c})),
        };
        let v = match result {
            Ok(v) => v,
            Err(DropboxError::Api {
                status: 409,
                summary,
            }) if summary.starts_with("reset") => {
                return Ok(None);
            }
            // A new app folder does not exist until something is written.
            Err(DropboxError::Api {
                status: 409,
                summary,
            }) if cursor.is_none() && summary.starts_with("path/not_found") => {
                return Ok(Some(Page {
                    changes: Vec::new(),
                    cursor: String::new(),
                    has_more: false,
                }));
            }
            Err(e) => return Err(e),
        };
        let mut changes = Vec::new();
        for e in v["entries"].as_array().into_iter().flatten() {
            let Some(path) = e["path_display"]
                .as_str()
                .map(|p| p.trim_start_matches('/'))
            else {
                continue;
            };
            let path = path.to_owned();
            match e[".tag"].as_str() {
                Some("file") => changes.push(Change::File {
                    path,
                    content_hash: e["content_hash"].as_str().unwrap_or_default().to_owned(),
                }),
                Some("folder") => changes.push(Change::Folder { path }),
                Some("deleted") => changes.push(Change::Deleted { path }),
                _ => {}
            }
        }
        Ok(Some(Page {
            changes,
            cursor: v["cursor"].as_str().unwrap_or_default().to_owned(),
            has_more: v["has_more"].as_bool().unwrap_or(false),
        }))
    }

    /// A file's bytes, or `None` when it is not there.
    pub fn download(&mut self, path: &str) -> Result<Option<Vec<u8>>> {
        let arg = header_json(&json!({"path": format!("/{path}")}));
        let url = format!("{CONTENT}/files/download");
        let (mut resp, status) = self.call(|a, t| {
            a.post(&url)
                .header("Authorization", &format!("Bearer {t}"))
                .header("Dropbox-API-Arg", &arg)
                .send_empty()
        })?;
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(|e| DropboxError::Network(e.to_string()))?;
        match status {
            200 => Ok(Some(bytes)),
            409 => {
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                match api_error(409, &body) {
                    DropboxError::Api { summary, .. } if summary.starts_with("path/not_found") => {
                        Ok(None)
                    }
                    e => Err(e),
                }
            }
            _ => Err(api_error(
                status,
                &serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            )),
        }
    }

    /// Replace a file (creating its folders), without a notification.
    pub fn upload(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
        let arg = header_json(&json!({
            "path": format!("/{path}"),
            "mode": "overwrite",
            "mute": true,
            "strict_conflict": false,
        }));
        let url = format!("{CONTENT}/files/upload");
        let (mut resp, status) = self.call(|a, t| {
            a.post(&url)
                .header("Authorization", &format!("Bearer {t}"))
                .header("Dropbox-API-Arg", &arg)
                .header("Content-Type", "application/octet-stream")
                .send(bytes)
        })?;
        if status == 200 {
            return Ok(());
        }
        let body: Value = resp.body_mut().read_json().unwrap_or(Value::Null);
        Err(api_error(status, &body))
    }

    /// Remove a file or folder. A missing one is fine.
    pub fn delete(&mut self, path: &str) -> Result<()> {
        match self.rpc("files/delete_v2", &json!({"path": format!("/{path}")})) {
            Ok(_) => Ok(()),
            Err(DropboxError::Api {
                status: 409,
                summary,
            }) if summary.starts_with("path_lookup/not_found") => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Move a file or folder. A missing source is fine (nothing to move).
    pub fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        let arg = json!({
            "from_path": format!("/{from}"),
            "to_path": format!("/{to}"),
            "autorename": false,
            "allow_ownership_transfer": false,
        });
        match self.rpc("files/move_v2", &arg) {
            Ok(_) => Ok(()),
            Err(DropboxError::Api {
                status: 409,
                summary,
            }) if summary.starts_with("from_lookup/not_found") => Ok(()),
            Err(e) => Err(e),
        }
    }
}

fn api_error(status: u16, body: &Value) -> DropboxError {
    let summary = body
        .get("error_summary")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| body.to_string());
    DropboxError::Api { status, summary }
}

/// JSON for the `Dropbox-API-Arg` header: every character past ASCII is
/// written as `\uXXXX`, as HTTP headers must be ASCII.
pub fn header_json(v: &Value) -> String {
    let mut out = String::new();
    for c in v.to_string().chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for unit in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

/// Dropbox's content hash: SHA-256 of the SHA-256 of every 4 MiB block.
pub fn content_hash(bytes: &[u8]) -> String {
    let mut all = Sha256::new();
    for block in bytes.chunks(4 * 1024 * 1024) {
        all.update(Sha256::digest(block));
    }
    let digest = all.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_is_the_hash_of_the_verifier() {
        let p = Pkce::new();
        assert!(
            p.verifier.len() >= 43,
            "RFC 7636 asks for 43 to 128 characters"
        );
        assert_eq!(
            p.challenge,
            URL_SAFE_NO_PAD.encode(Sha256::digest(p.verifier.as_bytes()))
        );
        assert_ne!(Pkce::new().verifier, p.verifier);
        let url = p.authorize_url("key1", "http://localhost:53682/dropbox");
        assert!(url.contains("client_id=key1"));
        assert!(url.contains("redirect_uri=http%3A%2F%2Flocalhost%3A53682%2Fdropbox"));
        assert!(url.contains("token_access_type=offline"));
        assert!(url.contains("code_challenge_method=S256"));
    }

    #[test]
    fn query_values_round_trip() {
        for s in ["abc", "a b+c/d?e=f&g", "ünï"] {
            assert_eq!(decode(&encode(s)), s);
        }
        assert_eq!(decode("a+b%2Fc"), "a b/c");
        assert_eq!(decode("100%"), "100%");
    }

    #[test]
    fn header_json_is_ascii() {
        let h = header_json(&json!({"path": "/Tugas ü 😀"}));
        assert!(h.is_ascii());
        assert_eq!(
            serde_json::from_str::<Value>(&h).unwrap()["path"],
            "/Tugas ü 😀"
        );
    }

    #[test]
    fn the_browser_hands_the_code_back() {
        use std::net::TcpStream;
        let port = 53_999;
        let cancel = AtomicBool::new(false);
        let waiter = std::thread::spawn(move || {
            wait_for_code(port, "/dropbox", "st8", Duration::from_secs(10), &cancel)
        });
        let ask = |target: &str| -> String {
            for _ in 0..50 {
                if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
                    write!(s, "GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
                    let mut out = String::new();
                    let _ = s.read_to_string(&mut out);
                    return out;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("nothing listens");
        };
        assert!(ask("/favicon.ico").starts_with("HTTP/1.1 404"));
        let page = ask("/dropbox?code=abc%2B1&state=st8");
        assert!(page.contains("connected to Dropbox"));
        assert_eq!(waiter.join().unwrap().unwrap(), "abc+1");
    }

    #[test]
    fn content_hash_matches_dropbox() {
        // Dropbox documents the hash of an empty file as SHA-256 of nothing
        // hashed once more: no blocks, so the outer hash of no input.
        assert_eq!(
            content_hash(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let one = Sha256::digest(Sha256::digest(b"abc"));
        let hex: String = one.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(content_hash(b"abc"), hex);
    }
}
