//! Sending torrents to a qBittorrent on another computer through its Web API (directly, or through a qui
//! client proxy URL), instead of launching the torrent application on this PC.
//!
//! The connection ([`RemoteClient`]: address, sign-in) lives under its own `app_settings` key
//! ([`TORRENT_REMOTE_KEY`]), never in `AppSettings` or a settings backup, and is never logged or sent to the
//! frontend: the frontend gets [`RemoteClientInfo`]. A qui proxy URL holds its key in the path, so URLs are
//! only ever shown or logged as their host ([`host_label`], [`display_url`]).

use crate::db::{key_within, normalize_dir_key, PathMapping};
use reqwest::header::{COOKIE, REFERER, SET_COOKIE};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

/// `app_settings` key of the [`RemoteClient`] (device database, not backed up).
pub const TORRENT_REMOTE_KEY: &str = "torrent_remote";
/// Tag on every torrent Tora adds, so its own torrents can be told apart.
pub const REMOTE_TAG: &str = "tora";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAuth {
    /// No sign-in: a qui proxy URL (the key is in the URL), or a qBittorrent that skips it for this network.
    #[default]
    None,
    /// qBittorrent 5.2+ API key (`Authorization: Bearer qbt_…`).
    ApiKey,
    /// Username and password (a session cookie).
    Login,
}

/// The stored connection. No `Debug`: it holds secrets.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RemoteClient {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub auth: RemoteAuth,
    #[serde(default)]
    pub username: String,
    /// The API key or the password.
    #[serde(default)]
    pub secret: String,
}

/// What the frontend sees of the connection.
#[derive(Debug, Clone, Serialize)]
pub struct RemoteClientInfo {
    /// The address with its path hidden (`http://server:7476/…`).
    pub url: String,
    pub auth: RemoteAuth,
    pub username: String,
    pub has_url: bool,
    pub has_secret: bool,
}

/// A change from Settings → Torrents: `url` / `secret` left out keep the stored ones (the fields are write-only).
#[derive(Clone, Deserialize)]
pub struct RemoteClientInput {
    #[serde(default)]
    pub url: Option<String>,
    pub auth: RemoteAuth,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub secret: Option<String>,
}

impl RemoteClient {
    pub fn info(&self) -> RemoteClientInfo {
        RemoteClientInfo {
            url: display_url(&self.url),
            auth: self.auth,
            username: self.username.clone(),
            has_url: !self.url.trim().is_empty(),
            has_secret: !self.secret.is_empty(),
        }
    }

    pub fn apply(&mut self, input: RemoteClientInput) {
        if let Some(url) = input.url {
            self.url = url.trim().to_string();
        }
        self.auth = input.auth;
        self.username = input.username.trim().to_string();
        if let Some(secret) = input.secret {
            self.secret = secret.trim().to_string();
        }
    }
}

fn parse_url(url: &str) -> Option<reqwest::Url> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let with_scheme = if url.contains("://") { url.to_string() } else { format!("http://{}", url) };
    reqwest::Url::parse(&with_scheme)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

/// `host[:port]`, for messages and logs.
pub fn host_label(url: &str) -> String {
    parse_url(url)
        .map(|u| match u.port() {
            Some(port) => format!("{}:{}", u.host_str().unwrap_or(""), port),
            None => u.host_str().unwrap_or("").to_string(),
        })
        .unwrap_or_default()
}

/// The address without anything after the host (a qui proxy URL's key is its path).
pub fn display_url(url: &str) -> String {
    match parse_url(url) {
        Some(u) => {
            let hidden = !matches!(u.path(), "" | "/") || u.query().is_some();
            format!("{}://{}{}", u.scheme(), host_label(url), if hidden { "/…" } else { "" })
        }
        None => String::new(),
    }
}

/// The base the API paths go after: the URL without a trailing `/` or `/api/v2`.
fn api_base(url: &str) -> Result<String, String> {
    let u = parse_url(url).ok_or_else(|| {
        if url.trim().is_empty() {
            "Set the qBittorrent Web UI address in Settings → Torrents".to_string()
        } else {
            "The qBittorrent Web UI address isn't a valid http(s) address".to_string()
        }
    })?;
    let mut base = u.as_str().trim_end_matches('/').to_string();
    for suffix in ["/api/v2", "/api"] {
        if base.to_ascii_lowercase().ends_with(suffix) {
            base.truncate(base.len() - suffix.len());
        }
    }
    Ok(base)
}

/// `local` translated through the mapping with the longest matching folder on this PC; `None` when no
/// mapping covers it.
pub fn map_to_remote(local: &str, mappings: &[PathMapping]) -> Option<String> {
    let local = local.trim();
    let key = normalize_dir_key(local);
    let (mapping, mapping_key) = mappings
        .iter()
        .filter(|m| !m.local.trim().is_empty() && !m.remote.trim().is_empty())
        .map(|m| (m, normalize_dir_key(m.local.trim())))
        .filter(|(_, k)| !k.is_empty() && (*k == key || key_within(&key, k)))
        .max_by_key(|(_, k)| k.len())?;
    // Segments rather than bytes: lowercasing can change a name's length
    let parts: Vec<&str> = local.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    let skip = mapping_key.split('\\').filter(|s| !s.is_empty()).count();
    let remote = mapping.remote.trim();
    let sep = if remote.contains('/') || !remote.contains('\\') { '/' } else { '\\' };
    let mut out = remote.trim_end_matches(['/', '\\']).to_string();
    if out.is_empty() {
        out.push(sep);
    }
    for part in parts.iter().skip(skip) {
        if !out.ends_with(sep) {
            out.push(sep);
        }
        out.push_str(part);
    }
    Some(out)
}

/// A path on a Windows server (`D:\Anime`, `\\nas\share`): its names are compared without case.
fn windows_path(path: &str) -> bool {
    path.contains('\\') || path.as_bytes().get(1) == Some(&b':')
}

/// `remote` (a path as the server sees it) translated back through the mapping with the longest matching
/// server folder, by whole folder names; `None` when no mapping covers it.
pub fn map_to_local(remote: &str, mappings: &[PathMapping]) -> Option<String> {
    let parts = |p: &str| -> Vec<String> { p.split(['\\', '/']).filter(|s| !s.is_empty()).map(str::to_string).collect() };
    let remote_parts = parts(remote.trim());
    let (mapping, skip) = mappings
        .iter()
        .filter(|m| !m.local.trim().is_empty() && !m.remote.trim().is_empty())
        .filter_map(|m| {
            let folder = parts(m.remote.trim());
            let ignore_case = windows_path(m.remote.trim());
            let same = |a: &String, b: &String| if ignore_case { a.to_lowercase() == b.to_lowercase() } else { a == b };
            (folder.len() <= remote_parts.len() && folder.iter().zip(&remote_parts).all(|(a, b)| same(a, b)))
                .then_some((m, folder.len()))
        })
        .max_by_key(|(_, n)| *n)?;
    let local = mapping.local.trim();
    let sep = if local.starts_with('/') { '/' } else { '\\' };
    let mut out = local.trim_end_matches(['\\', '/']).to_string();
    for part in &remote_parts[skip..] {
        out.push(sep);
        out.push_str(part);
    }
    if out.ends_with(':') {
        out.push('\\');
    }
    Some(out)
}

/// A torrent in qBittorrent's list (`/api/v2/torrents/info`), only the fields Tora reads.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RemoteTorrent {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub save_path: String,
    /// The file of a one-file torrent, else its top folder (qBittorrent 4.3.2+).
    #[serde(default)]
    pub content_path: String,
    /// Unix second it finished.
    #[serde(default)]
    pub completion_on: i64,
}

impl RemoteTorrent {
    /// Where its files are, as the server sees it.
    pub fn content(&self) -> String {
        if !self.content_path.trim().is_empty() {
            return self.content_path.trim().to_string();
        }
        let base = self.save_path.trim().trim_end_matches(['\\', '/']);
        let sep = if windows_path(base) && !base.contains('/') { '\\' } else { '/' };
        format!("{}{}{}", base, sep, self.name)
    }
}

/// What is added: the `.torrent` Tora downloaded (the server never has to reach the site), or a magnet.
pub enum AddItem {
    File { name: String, bytes: Vec<u8> },
    Magnet(String),
}

/// The text fields of `/api/v2/torrents/add`. A save folder turns automatic torrent management off for the
/// torrent, or qBittorrent would use the category's folder instead.
pub fn add_fields(item: &AddItem, savepath: Option<&str>, category: &str) -> Vec<(&'static str, String)> {
    let mut fields = Vec::new();
    if let AddItem::Magnet(magnet) = item {
        fields.push(("urls", magnet.clone()));
    }
    if let Some(path) = savepath.map(str::trim).filter(|p| !p.is_empty()) {
        fields.push(("savepath", path.to_string()));
        fields.push(("autoTMM", "false".to_string()));
    }
    if !category.trim().is_empty() {
        fields.push(("category", category.trim().to_string()));
    }
    fields.push(("tags", REMOTE_TAG.to_string()));
    fields
}

fn quote_name(name: &str) -> String {
    name.chars().filter(|c| !matches!(c, '"' | '\r' | '\n')).collect()
}

/// A `multipart/form-data` body: the fields, then the `.torrent` as `torrents`.
fn multipart_body(boundary: &str, fields: &[(&'static str, String)], file: Option<(&str, &[u8])>) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(
            format!("--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n", boundary, name, value).as_bytes(),
        );
    }
    if let Some((filename, bytes)) = file {
        body.extend_from_slice(
            format!(
                "--{}\r\nContent-Disposition: form-data; name=\"torrents\"; filename=\"{}\"\r\nContent-Type: application/x-bittorrent\r\n\r\n",
                boundary,
                quote_name(filename)
            )
            .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{}--\r\n", boundary).as_bytes());
    body
}

/// The signed-in session's cookie, per address + user (in memory only).
static SESSION: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Drops the session (the connection changed).
pub fn forget_session() {
    if let Ok(mut s) = SESSION.lock() {
        *s = None;
    }
}

/// One remote qBittorrent.
pub struct Remote {
    base: String,
    host: String,
    client: RemoteClient,
    http: reqwest::Client,
}

impl Remote {
    pub fn new(client: &RemoteClient) -> Result<Self, String> {
        let base = api_base(&client.url)?;
        match client.auth {
            RemoteAuth::ApiKey if client.secret.trim().is_empty() => {
                return Err("Enter the qBittorrent API key in Settings → Torrents".into())
            }
            RemoteAuth::Login if client.username.trim().is_empty() => {
                return Err("Enter the qBittorrent username in Settings → Torrents".into())
            }
            _ => {}
        }
        let http = reqwest::Client::builder()
            .user_agent(crate::USER_AGENT)
            .connect_timeout(std::time::Duration::from_secs(8))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { host: host_label(&client.url), base, client: client.clone(), http })
    }

    /// `qBittorrent on <host>`.
    pub fn label(&self) -> String {
        format!("qBittorrent on {}", self.host)
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/v2/{}", self.base, path)
    }

    fn session_key(&self) -> String {
        format!("{}\n{}", self.base, self.client.username)
    }

    /// Never the error's own text: it carries the URL, and a qui proxy URL holds its key.
    fn unreachable(&self, e: reqwest::Error) -> String {
        let why = if e.is_timeout() {
            "it didn't answer in time".to_string()
        } else if e.is_connect() {
            "the connection failed".to_string()
        } else {
            e.without_url().to_string()
        };
        format!("Couldn't reach {}: {}", self.host, why)
    }

    fn refused(&self, status: u16) -> String {
        match (status, self.client.auth) {
            (401 | 403, RemoteAuth::ApiKey) => "qBittorrent refused the API key".into(),
            (401 | 403, RemoteAuth::Login) => "qBittorrent refused the sign-in".into(),
            (401 | 403, RemoteAuth::None) => {
                "qBittorrent asked for a sign-in: add one, or check the address (a qui proxy URL includes its key)".into()
            }
            (404, _) => format!("No qBittorrent Web API at {}", self.host),
            (415, _) => "qBittorrent couldn't read the torrent".into(),
            (status, _) => format!("qBittorrent answered HTTP {}", status),
        }
    }

    async fn login(&self) -> Result<String, String> {
        let resp = self
            .http
            .post(self.url("auth/login"))
            .header(REFERER, format!("{}/", self.base))
            .form(&[("username", self.client.username.trim()), ("password", self.client.secret.as_str())])
            .send()
            .await
            .map_err(|e| self.unreachable(e))?;
        let status = resp.status().as_u16();
        // `SID=…` (or the per-port name newer versions use): sent back as it came
        let cookie = resp
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|v| v.split(';').next())
            .find(|pair| pair.contains('='))
            .map(str::to_string);
        let body = resp.text().await.unwrap_or_default();
        if status == 403 {
            return Err("qBittorrent blocked this computer after too many failed sign-ins: wait, or restart it".into());
        }
        if status != 200 {
            return Err(self.refused(status));
        }
        if body.trim() == "Fails." {
            return Err("qBittorrent refused the username or password".into());
        }
        // No cookie: qBittorrent skips the sign-in for this network
        let cookie = cookie.unwrap_or_default();
        if let Ok(mut s) = SESSION.lock() {
            *s = Some((self.session_key(), cookie.clone()));
        }
        Ok(cookie)
    }

    async fn session_cookie(&self) -> Result<String, String> {
        let key = self.session_key();
        let cached = SESSION
            .lock()
            .ok()
            .and_then(|s| s.as_ref().filter(|(k, _)| *k == key).map(|(_, c)| c.clone()));
        match cached {
            Some(cookie) => Ok(cookie),
            None => self.login().await,
        }
    }

    /// Sends a request with the sign-in; a session that expired (403) signs in again once.
    async fn send<F>(&self, make: F) -> Result<(u16, String), String>
    where
        F: Fn() -> reqwest::RequestBuilder,
    {
        let mut signed_in_again = false;
        loop {
            let mut req = make().header(REFERER, format!("{}/", self.base));
            match self.client.auth {
                RemoteAuth::ApiKey => req = req.bearer_auth(self.client.secret.trim()),
                RemoteAuth::Login => {
                    let cookie = self.session_cookie().await?;
                    if !cookie.is_empty() {
                        req = req.header(COOKIE, cookie);
                    }
                }
                RemoteAuth::None => {}
            }
            let resp = req.send().await.map_err(|e| self.unreachable(e))?;
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            if status == 403 && self.client.auth == RemoteAuth::Login && !signed_in_again {
                forget_session();
                signed_in_again = true;
                continue;
            }
            return Ok((status, body));
        }
    }

    /// qBittorrent's version (`v5.2.0`): the connection test.
    pub async fn version(&self) -> Result<String, String> {
        let (status, body) = self.send(|| self.http.get(self.url("app/version"))).await?;
        if status != 200 {
            return Err(self.refused(status));
        }
        let version = body.trim();
        if version.is_empty() || version.len() > 40 || version.contains('<') {
            return Err(format!("No qBittorrent Web API at {}", self.host));
        }
        Ok(version.to_string())
    }

    /// The `limit` torrents with Tora's tag that finished last, newest first.
    pub async fn finished(&self, limit: u32) -> Result<Vec<RemoteTorrent>, String> {
        let limit = limit.to_string();
        let (status, body) = self
            .send(|| {
                self.http.get(self.url("torrents/info")).query(&[
                    ("filter", "completed"),
                    ("tag", REMOTE_TAG),
                    ("sort", "completion_on"),
                    ("reverse", "true"),
                    ("limit", limit.as_str()),
                ])
            })
            .await?;
        if status != 200 {
            return Err(self.refused(status));
        }
        serde_json::from_str(&body).map_err(|_| format!("{} sent a torrent list Tora couldn't read", self.label()))
    }

    /// Adds one torrent. `Ok(true)` when qBittorrent already had it.
    pub async fn add(&self, item: &AddItem, savepath: Option<&str>, category: &str) -> Result<bool, String> {
        let fields = add_fields(item, savepath, category);
        let boundary = format!(
            "----ToraBoundary{:x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let file = match item {
            AddItem::File { name, bytes } => Some((name.as_str(), bytes.as_slice())),
            AddItem::Magnet(_) => None,
        };
        let body = multipart_body(&boundary, &fields, file);
        let content_type = format!("multipart/form-data; boundary={}", boundary);
        let (status, text) = self
            .send(|| {
                self.http
                    .post(self.url("torrents/add"))
                    .header(reqwest::header::CONTENT_TYPE, content_type.clone())
                    .body(body.clone())
            })
            .await?;
        match status {
            200..=299 if text.trim() == "Fails." => Err("qBittorrent didn't add the torrent".into()),
            200..=299 => Ok(false),
            409 => Ok(true),
            _ => Err(self.refused(status)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn mapping(local: &str, remote: &str) -> PathMapping {
        PathMapping { local: local.into(), remote: remote.into() }
    }

    #[test]
    fn paths_map_through_the_longest_matching_folder() {
        let maps = [
            mapping(r"Y:\Anime", "/mnt/pool/Anime"),
            mapping(r"Y:\Anime\Airing\", "/mnt/fast/airing/"),
            mapping(r"\\nas\share", "/data"),
            mapping("", "/ignored"),
        ];
        assert_eq!(
            map_to_remote(r"Y:\Anime\Sousou no Frieren", &maps).as_deref(),
            Some("/mnt/pool/Anime/Sousou no Frieren")
        );
        // Case and separators on this side don't matter
        assert_eq!(map_to_remote("y:/anime/airing/Dandadan", &maps).as_deref(), Some("/mnt/fast/airing/Dandadan"));
        assert_eq!(map_to_remote(r"Y:\Anime", &maps).as_deref(), Some("/mnt/pool/Anime"));
        assert_eq!(map_to_remote(r"\\NAS\share\Anime Español\Show", &maps).as_deref(), Some("/data/Anime Español/Show"));
        // Whole folder names only
        assert_eq!(map_to_remote(r"Y:\Anime Español\Show", &maps), None);
        assert_eq!(map_to_remote(r"D:\Anime\Show", &maps), None);
        // A Windows server keeps backslashes; a root mapping keeps one separator
        assert_eq!(map_to_remote(r"Y:\Anime\Show", &[mapping(r"Y:\", r"E:\Torrents\")]).as_deref(), Some(r"E:\Torrents\Anime\Show"));
        assert_eq!(map_to_remote(r"Y:\Show", &[mapping(r"Y:\", "/")]).as_deref(), Some("/Show"));
    }

    #[test]
    fn server_paths_map_back_to_this_pc() {
        let mappings = vec![mapping(r"\\nas\Anime", "/data/anime"), mapping(r"Y:\Airing", "/data/anime/Airing")];
        assert_eq!(
            map_to_local("/data/anime/Airing/Show/Show - 01.mkv", &mappings).as_deref(),
            Some(r"Y:\Airing\Show\Show - 01.mkv")
        );
        assert_eq!(map_to_local("/data/anime/Other", &mappings).as_deref(), Some(r"\\nas\Anime\Other"));
        assert_eq!(map_to_local("/data/anime", &mappings).as_deref(), Some(r"\\nas\Anime"));
        // whole folder names, and Linux paths keep their case
        assert_eq!(map_to_local("/data/animeX/Show", &mappings), None);
        assert_eq!(map_to_local("/data/Anime/Show", &mappings), None);
        let mac = vec![mapping("/Volumes/Anime/", "/data/anime")];
        assert_eq!(map_to_local("/data/anime/Show/01.mkv", &mac).as_deref(), Some("/Volumes/Anime/Show/01.mkv"));
        assert_eq!(map_to_remote("/Volumes/Anime/Show", &mac).as_deref(), Some("/data/anime/Show"));
        let windows = vec![mapping(r"Z:\", r"D:\Torrents")];
        assert_eq!(map_to_local(r"d:\torrents\Show", &windows).as_deref(), Some(r"Z:\Show"));
        assert_eq!(map_to_local(r"D:\Torrents", &windows).as_deref(), Some(r"Z:\"));
    }

    #[test]
    fn a_torrent_without_content_path_is_in_its_save_folder() {
        let t = RemoteTorrent { name: "Show - 01.mkv".into(), save_path: "/data/anime/Show/".into(), ..Default::default() };
        assert_eq!(t.content(), "/data/anime/Show/Show - 01.mkv");
        let t = RemoteTorrent { content_path: "/data/x/[G] Show".into(), ..t };
        assert_eq!(t.content(), "/data/x/[G] Show");
    }

    #[test]
    fn add_fields_turn_off_automatic_management_only_with_a_folder() {
        let file = AddItem::File { name: "a.torrent".into(), bytes: b"d4:infoe".to_vec() };
        assert_eq!(
            add_fields(&file, Some("/mnt/pool/Anime/Show"), " anime "),
            vec![
                ("savepath", "/mnt/pool/Anime/Show".to_string()),
                ("autoTMM", "false".to_string()),
                ("category", "anime".to_string()),
                ("tags", "tora".to_string()),
            ]
        );
        let magnet = AddItem::Magnet("magnet:?xt=urn:btih:abc".into());
        assert_eq!(
            add_fields(&magnet, None, ""),
            vec![("urls", "magnet:?xt=urn:btih:abc".to_string()), ("tags", "tora".to_string())]
        );
    }

    #[test]
    fn urls_are_shown_without_their_path() {
        assert_eq!(display_url("http://server:7476/proxy/secretkey"), "http://server:7476/…");
        assert_eq!(display_url("https://qbit.example.org/"), "https://qbit.example.org");
        assert_eq!(display_url("192.168.1.10:8080"), "http://192.168.1.10:8080");
        assert_eq!(display_url("not a url"), "");
        assert_eq!(host_label("http://server:7476/proxy/secretkey"), "server:7476");
        assert_eq!(api_base("http://server:8080/api/v2/").unwrap(), "http://server:8080");
        assert_eq!(api_base("http://server:7476/proxy/key").unwrap(), "http://server:7476/proxy/key");
        assert!(api_base("").is_err());
        assert!(api_base("ftp://server").is_err());
    }

    #[test]
    fn input_keeps_secrets_it_leaves_out() {
        let mut client = RemoteClient {
            url: "http://server:7476/proxy/key".into(),
            auth: RemoteAuth::ApiKey,
            username: String::new(),
            secret: "qbt_secret".into(),
        };
        client.apply(RemoteClientInput { url: None, auth: RemoteAuth::Login, username: " admin ".into(), secret: None });
        assert_eq!(client.url, "http://server:7476/proxy/key");
        assert_eq!(client.secret, "qbt_secret");
        assert_eq!(client.username, "admin");
        let info = client.info();
        assert!(info.has_secret && info.has_url);
        assert_eq!(info.url, "http://server:7476/…");
    }

    /// A fake qBittorrent: answers each connection with the next response and records the requests.
    fn fake_qbittorrent(responses: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                // Headers, then the body by Content-Length
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&data).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let len = text[..end]
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                            .unwrap_or(0);
                        if data.len() >= end + 4 + len {
                            break;
                        }
                    }
                }
                seen.push(String::from_utf8_lossy(&data).to_string());
                stream.write_all(response.as_bytes()).unwrap();
            }
            seen
        });
        (url, handle)
    }

    fn http(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
            status,
            headers,
            body.len(),
            body
        )
    }

    #[tokio::test]
    async fn signs_in_again_when_the_session_expired() {
        let (url, server) = fake_qbittorrent(vec![
            http("200 OK", "Set-Cookie: SID=first; HttpOnly; path=/\r\n", "Ok."),
            http("403 Forbidden", "", "Forbidden"),
            http("200 OK", "Set-Cookie: SID=second; HttpOnly; path=/\r\n", "Ok."),
            http("200 OK", "", "Ok."),
        ]);
        forget_session();
        let client = RemoteClient {
            url: url.clone(),
            auth: RemoteAuth::Login,
            username: "admin".into(),
            secret: "hunter2".into(),
        };
        let remote = Remote::new(&client).unwrap();
        let item = AddItem::File { name: "Show - 01.torrent".into(), bytes: b"d4:infoe".to_vec() };
        assert_eq!(remote.add(&item, Some("/mnt/pool/Anime/Show"), "anime").await, Ok(false));
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("POST /api/v2/auth/login"));
        assert!(seen[0].contains("username=admin&password=hunter2"));
        assert!(seen[1].starts_with("POST /api/v2/torrents/add"));
        assert!(seen[1].to_ascii_lowercase().contains("cookie: sid=first"));
        assert!(seen[1].to_ascii_lowercase().contains(&format!("referer: {}/", url)));
        assert!(seen[2].starts_with("POST /api/v2/auth/login"));
        assert!(seen[3].to_ascii_lowercase().contains("cookie: sid=second"));
        assert!(seen[3].contains("name=\"savepath\"\r\n\r\n/mnt/pool/Anime/Show\r\n"));
        assert!(seen[3].contains("name=\"autoTMM\"\r\n\r\nfalse\r\n"));
        assert!(seen[3].contains("filename=\"Show - 01.torrent\""));
        assert!(seen[3].contains("d4:infoe"));
        forget_session();
    }

    #[tokio::test]
    async fn finished_torrents_are_read_newest_first_with_toras_tag() {
        let list = r#"[{"name":"[G] Show - 02.mkv","hash":"ab","content_path":"/data/anime/Show/[G] Show - 02.mkv","save_path":"/data/anime/Show","completion_on":1766200000,"progress":1}]"#;
        let (url, server) = fake_qbittorrent(vec![http("200 OK", "", list), http("200 OK", "", "<html>")]);
        let client = RemoteClient { url, auth: RemoteAuth::None, username: String::new(), secret: String::new() };
        let remote = Remote::new(&client).unwrap();
        let torrents = remote.finished(20).await.unwrap();
        assert_eq!(torrents.len(), 1);
        assert_eq!(torrents[0].completion_on, 1766200000);
        assert_eq!(torrents[0].content(), "/data/anime/Show/[G] Show - 02.mkv");
        assert!(remote.finished(1).await.is_err());
        let seen = server.join().unwrap();
        let request = seen[0].lines().next().unwrap();
        assert!(request.starts_with("GET /api/v2/torrents/info?"));
        for part in ["filter=completed", "tag=tora", "sort=completion_on", "reverse=true", "limit=20"] {
            assert!(request.contains(part), "{} in {}", part, request);
        }
    }

    #[tokio::test]
    async fn api_keys_go_in_the_header_and_refusals_are_explained() {
        let (url, server) = fake_qbittorrent(vec![
            http("200 OK", "", "v5.2.0"),
            http("401 Unauthorized", "", ""),
        ]);
        let client = RemoteClient { url, auth: RemoteAuth::ApiKey, username: String::new(), secret: "qbt_key".into() };
        let remote = Remote::new(&client).unwrap();
        assert_eq!(remote.version().await, Ok("v5.2.0".to_string()));
        assert_eq!(remote.version().await, Err("qBittorrent refused the API key".to_string()));
        let seen = server.join().unwrap();
        assert!(seen[0].starts_with("GET /api/v2/app/version"));
        assert!(seen[0].to_ascii_lowercase().contains("authorization: bearer qbt_key"));
    }

    #[tokio::test]
    async fn unreachable_servers_never_show_the_url() {
        // A port nothing listens on
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let client = RemoteClient {
            url: format!("http://127.0.0.1:{}/proxy/secretkey", port),
            ..Default::default()
        };
        let err = Remote::new(&client).unwrap().version().await.unwrap_err();
        assert!(err.starts_with(&format!("Couldn't reach 127.0.0.1:{}", port)), "{}", err);
        assert!(!err.contains("secretkey"), "{}", err);
    }
}
