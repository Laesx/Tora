//! Signing in through the browser: the listener on `127.0.0.1:8096` every tracker redirects to, and what
//! follows a sign-in. The code flow's pending state is in [`crate::sign_in`].

use super::AppCore;
use crate::db::AccountInfo;
use crate::events::CoreEvent;
use crate::sign_in;
use crate::sync::TrackerSyncService;
use crate::trackers::{AccessTokens, AuthMethod, TrackerRegistry, TrackerUserProfile};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Registered with every tracker as the redirect address: it can't change.
const LISTEN_ADDR: &str = "127.0.0.1:8096";
/// Reads `#access_token=...` from the address (only the page can) and sends it back to the listener.
const ANILIST_CALLBACK_HTML: &str = include_str!("anilist_callback.html");

impl AppCore {
    /// Start signing in to `tracker` the way its descriptor says. Browser flows open the tracker's page and
    /// finish on the local listener ([`CoreEvent::AuthUpdated`] once the account is stored).
    pub async fn start_sign_in(self: &Arc<Self>, tracker: &str) -> Result<(), String> {
        let descriptor = self
            .trackers
            .get(tracker)
            .ok_or_else(|| format!("Unknown tracker `{}`", tracker))?
            .descriptor();
        self.listen_for_sign_in();
        let url = match descriptor.auth {
            AuthMethod::BrowserToken { authorize_url } => authorize_url,
            AuthMethod::BrowserCode {
                authorize_url,
                redirect_path,
            } => sign_in::begin(&descriptor.id, &authorize_url, &redirect_path)?,
        };
        crate::system::open_url(&url)
    }

    /// Switch to an account whose sign-in is stored on this computer (no new sign-in), then sync it.
    pub async fn switch_account(&self, tracker: &str, user_id: i64) -> Result<AccountInfo, String> {
        let outcome = self.sync.switch_to_stored_account(tracker, user_id).await?;
        let account = outcome.account.ok_or_else(|| "That account has no stored sign-in".to_string())?;
        if outcome.account_switched || outcome.new_account {
            self.after_sign_in(&account);
        }
        Ok(account)
    }

    /// Tell the app and sync the newly linked account in the background (the service sends
    /// `SyncStarted` and `ListSynced` / `SyncFailed`).
    fn after_sign_in(&self, account: &AccountInfo) {
        // The cached now-playing anime may be the previous account's (ids are per tracker)
        self.discord.clear_cache();
        self.emit(CoreEvent::AuthUpdated(account.clone()));
        let sync = self.sync.clone();
        self.rt.spawn(async move {
            let _ = sync.pull("post_auth").await;
        });
    }

    /// Opens the listener unless it is open already. The port can be taken (another Tora): the next
    /// sign-in tries again.
    pub(super) fn listen_for_sign_in(self: &Arc<Self>) {
        if self.sign_in_listening.swap(true, Ordering::SeqCst) {
            return;
        }
        let core = self.clone();
        self.rt.spawn(async move {
            if let Ok(listener) = tokio::net::TcpListener::bind(LISTEN_ADDR).await {
                while let Ok((stream, _addr)) = listener.accept().await {
                    let core = core.clone();
                    tokio::spawn(async move { handle_request(&core, stream).await });
                }
            }
            core.sign_in_listening.store(false, Ordering::SeqCst);
        });
    }
}

fn extract_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let k = parts.next()?.trim();
        let v = parts.next().unwrap_or("").trim();
        if k == key && !v.is_empty() {
            return Some(
                urlencoding::decode(v)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| v.to_string()),
            );
        }
    }
    None
}

async fn handle_request(core: &AppCore, mut stream: tokio::net::TcpStream) {
    let mut buf = vec![0u8; 8192];
    let n = match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        stream.read(&mut buf),
    )
    .await
    {
        Ok(Ok(n)) if n > 0 => n,
        _ => return,
    };

    let req_str = String::from_utf8_lossy(&buf[..n]);
    let first_line = req_str.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let _method = parts.next().unwrap_or("GET");
    let full_path = parts.next().unwrap_or("/");

    if full_path.starts_with("/favicon.ico") {
        let resp = "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(resp.as_bytes()).await;
        let _ = stream.shutdown().await;
        return;
    }

    let (path, query) = match full_path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (full_path, ""),
    };

    // Authorization-code trackers (MyAnimeList) redirect here with `code` and `state`
    let redirect_paths: Vec<String> = core
        .trackers
        .descriptors()
        .into_iter()
        .filter_map(|d| match d.auth {
            AuthMethod::BrowserCode { redirect_path, .. } => Some(redirect_path),
            _ => None,
        })
        .collect();
    let state = extract_query_param(query, "state");
    match sign_in::take(path, state.as_deref(), &redirect_paths) {
        sign_in::Callback::NotOurs => {}
        sign_in::Callback::Stale => {
            // A refusal may come back without the state
            let page = if extract_query_param(query, "error").as_deref() == Some("access_denied") {
                sign_in::result_page(false, "Sign-in was cancelled", "You can close this tab.")
            } else {
                sign_in::result_page(
                    false,
                    "This sign-in link has expired",
                    "Start signing in again from Tora (Settings → Tracker).",
                )
            };
            write_html(&mut stream, "400 Bad Request", &page).await;
            return;
        }
        sign_in::Callback::Pending(pending) => {
            match finish_code_sign_in(&pending, query, &core.trackers, &core.sync).await {
                Ok(account) => {
                    let page = sign_in::result_page(
                        true,
                        &format!("Signed in as @{}", account.username),
                        "You can close this tab.",
                    );
                    write_html(&mut stream, "200 OK", &page).await;
                    core.after_sign_in(&account);
                }
                Err(err) => {
                    log::warn!(target: "sync", "{} sign-in failed: {}", pending.tracker, err);
                    let page = sign_in::result_page(false, "Sign-in failed", &err);
                    write_html(&mut stream, "400 Bad Request", &page).await;
                }
            }
            return;
        }
    }

    // AniList's browser-token flow: the callback page below reads the token from the URL fragment and
    // sends it here
    if path.starts_with("/AniSync/token") || query.contains("access_token=") {
        if let Some(token) = extract_query_param(query, "access_token") {
            let result: Result<(AccountInfo, TrackerUserProfile), String> = async {
                let tracker = core
                    .trackers
                    .get("anilist")
                    .ok_or_else(|| "AniList is not available".to_string())?;
                let profile = core.sync.fetch_profile(&tracker.descriptor().id, &token).await?;

                // Keeps the list for the same account; a different account switches to its own.
                let outcome = core.sync.sign_in("anilist", AccessTokens::access_only(&token), &profile).await?;
                let account = outcome.account.ok_or_else(|| "Sign-in stored no account".to_string())?;
                Ok((account, profile))
            }
            .await;

            match result {
                Ok((account, profile)) => {
                    let body = serde_json::json!({
                        "ok": true,
                        "username": profile.username,
                        "avatar_url": profile.avatar_url,
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                    core.after_sign_in(&account);
                    return;
                }
                Err(err) => {
                    let body = serde_json::json!({
                        "ok": false,
                        "error": err,
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                    return;
                }
            }
        }
    }

    // Serve the HTML callback page that reads `#access_token=...` from `window.location.hash`
    let body = ANILIST_CALLBACK_HTML.as_bytes();
    let headers = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(headers.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.shutdown().await;
}

async fn write_html(stream: &mut tokio::net::TcpStream, status: &str, page: &str) {
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        status,
        page.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(page.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// The tracker's redirect of a code sign-in: trade the code for tokens and sign the account in.
async fn finish_code_sign_in(
    pending: &sign_in::PendingSignIn,
    query: &str,
    trackers: &TrackerRegistry,
    sync: &TrackerSyncService,
) -> Result<AccountInfo, String> {
    let tracker = trackers
        .get(&pending.tracker)
        .ok_or_else(|| format!("Unknown tracker `{}`", pending.tracker))?;
    let name = tracker.descriptor().name;
    if let Some(error) = extract_query_param(query, "error") {
        return Err(if error == "access_denied" {
            format!("{} sign-in was cancelled.", name)
        } else {
            extract_query_param(query, "message")
                .or_else(|| extract_query_param(query, "hint"))
                .unwrap_or(error)
        });
    }
    // The state ties the redirect to the sign-in Tora started (no other page can sign an account in)
    if extract_query_param(query, "state").as_deref() != Some(pending.state.as_str()) {
        return Err("Sign-in session mismatch. Try signing in again.".into());
    }
    let code = extract_query_param(query, "code").ok_or_else(|| format!("{} sent no authorization code.", name))?;
    let tokens = sync.exchange_code(&pending.tracker, &code, &pending.verifier).await?;
    let profile = sync.fetch_profile(&pending.tracker, &tokens.access_token).await?;
    let outcome = sync.sign_in(&pending.tracker, tokens, &profile).await?;
    outcome.account.ok_or_else(|| "Sign-in stored no account".to_string())
}
