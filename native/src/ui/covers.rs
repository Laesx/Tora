//! Covers: the CDN size rule from `src/lib/covers.ts`, an HTTP client limited to the covers' hosts, and
//! an image cache with a bound.
//!
//! GPUI 0.3.0's `img(url)` without an image cache goes through the window's asset cache, which keeps
//! every decoded picture (RAM and GPU texture) until the app quits (limusic D51). Inside
//! `image_cache(CoverCache)` the loads skip that cache, and the oldest picture past `max_items` is
//! dropped with `cx.drop_image` (RAM and texture). Downloads are kept separately (`ByteCache`, bounded
//! in bytes), so a cover scrolled back into view decodes again without a new download.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::anyhow;
use gpui::http_client::{http::HeaderValue, AsyncBody, HttpClient, Request, Response, Url};
use gpui::{
    hash, point, px, App, Bounds, Context, Corners, ImageCache, ImageCacheError, ImageCacheItem, Pixels, RenderImage,
    Resource, SharedString, Window,
};

/// Port of `getOptimizedCoverUrl` (`src/lib/covers.ts`).
pub fn optimized_cover_url(url: &str, large: bool) -> String {
    if url.contains("/media/anime/cover/") {
        if !large {
            return url
                .replace("/media/anime/cover/extraLarge/", "/media/anime/cover/medium/")
                .replace("/media/anime/cover/large/", "/media/anime/cover/medium/");
        }
        return url.replace("/media/anime/cover/extraLarge/", "/media/anime/cover/large/");
    }
    url.to_string()
}

// ---------------------------------------------------------------------------------------------------
// HTTP

/// The only network access of the interface itself: GETs to the covers' CDNs.
fn allowed(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else { return false };
    if parsed.scheme() != "https" {
        return false;
    }
    let host = parsed.host_str().unwrap_or_default();
    host == "anilist.co" || host.ends_with(".anilist.co") || host.ends_with(".myanimelist.net")
}

/// Downloaded pictures, newest kept up to `limit` bytes.
struct ByteCache {
    map: HashMap<String, bytes::Bytes>,
    order: VecDeque<String>,
    size: usize,
    limit: usize,
}

impl ByteCache {
    fn get(&mut self, url: &str) -> Option<bytes::Bytes> {
        self.map.get(url).cloned()
    }

    fn insert(&mut self, url: String, data: bytes::Bytes) {
        if self.map.contains_key(&url) || data.len() > self.limit {
            return;
        }
        self.size += data.len();
        self.order.push_back(url.clone());
        self.map.insert(url, data);
        while self.size > self.limit {
            let Some(old) = self.order.pop_front() else { break };
            if let Some(d) = self.map.remove(&old) {
                self.size -= d.len();
            }
        }
    }
}

pub struct CoverHttp {
    client: reqwest::Client,
    runtime: tokio::runtime::Handle,
    cache: Arc<Mutex<ByteCache>>,
}

impl CoverHttp {
    pub fn new(cache_bytes: usize, runtime: tokio::runtime::Handle) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent("Tora")
            .timeout(std::time::Duration::from_secs(20))
            .build()?;
        let cache = ByteCache { map: HashMap::new(), order: VecDeque::new(), size: 0, limit: cache_bytes };
        Ok(Self { client, runtime, cache: Arc::new(Mutex::new(cache)) })
    }
}

fn response(status: u16, data: bytes::Bytes) -> anyhow::Result<Response<AsyncBody>> {
    Ok(Response::builder().status(status).body(AsyncBody::from_bytes(data))?)
}

impl HttpClient for CoverHttp {
    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        req: Request<AsyncBody>,
    ) -> futures::future::BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let url = req.uri().to_string();
        if req.method() != gpui::http_client::Method::GET || !allowed(&url) {
            return Box::pin(async move { Err(anyhow!("not a cover URL, refused: {url}")) });
        }
        if let Some(data) = self.cache.lock().unwrap().get(&url) {
            return Box::pin(async move { response(200, data) });
        }
        let client = self.client.clone();
        let cache = self.cache.clone();
        let task = self.runtime.spawn(async move {
            let resp = client.get(&url).send().await?;
            let status = resp.status().as_u16();
            let data = resp.bytes().await?;
            if (200..300).contains(&status) {
                cache.lock().unwrap().insert(url, data.clone());
            }
            anyhow::Ok((status, data))
        });
        Box::pin(async move {
            let (status, data) = task.await??;
            response(status, data)
        })
    }
}

// ---------------------------------------------------------------------------------------------------
// Decoded pictures

/// LRU over decoded pictures; what falls out gives its RAM and GPU texture back (`cx.drop_image`).
pub struct CoverCache {
    max_items: usize,
    /// Most recently used last.
    order: VecDeque<u64>,
    items: HashMap<u64, ImageCacheItem>,
    /// Covers first asked for while not decoded yet, and when they arrived (`None`: still loading)
    arrivals: HashMap<u64, Option<Instant>>,
    /// When covers that couldn't be loaded were seen failing
    failed: HashMap<u64, Instant>,
}

/// How long until a cover that couldn't be loaded is tried again, the next time it is drawn.
const TRY_AGAIN: Duration = Duration::from_secs(30);

/// How long a cover that arrived late takes to fade in.
const ARRIVE: f32 = 0.22;

/// A cover to paint now: the picture (once it is decoded) and how far it has faded in.
pub struct Cover {
    pub image: Option<Arc<RenderImage>>,
    pub alpha: f32,
}

impl CoverCache {
    /// The cover at `url`. One that has to be downloaded or decoded first fades in; one that is ready
    /// (scrolled back into view) shows at once. The view asking is drawn again when it arrives.
    pub fn cover(&mut self, url: &str, window: &mut Window, cx: &mut App) -> Cover {
        if url.is_empty() {
            return Cover { image: None, alpha: 0. };
        }
        let resource = Resource::Uri(SharedString::from(url.to_string()).into());
        let key = hash(&resource);
        let image = self.load(&resource, window, cx).and_then(|r| r.ok());
        let alpha = match (&image, self.arrivals.get(&key).copied()) {
            (None, _) => {
                self.arrivals.insert(key, None);
                0.
            }
            (Some(_), None) => 1.,
            (Some(_), Some(None)) => {
                self.arrivals.insert(key, Some(Instant::now()));
                0.
            }
            (Some(_), Some(Some(at))) => {
                let t = at.elapsed().as_secs_f32() / ARRIVE;
                if t >= 1. {
                    self.arrivals.remove(&key);
                    1.
                } else {
                    1. - (1. - t) * (1. - t)
                }
            }
        };
        Cover { image, alpha }
    }

    /// The cover at `url` if it is decoded already.
    pub fn ready(&self, url: &str) -> Option<Arc<RenderImage>> {
        let resource = Resource::Uri(SharedString::from(url.to_string()).into());
        self.items.get(&hash(&resource))?.get()?.ok()
    }

    /// Room for at least `n` pictures: fewer than are on screen would load in circles.
    pub fn reserve(&mut self, n: usize) {
        self.max_items = self.max_items.max(n);
    }

    pub fn new(max_items: usize, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            for (_, item) in std::mem::take(&mut this.items) {
                if let Some(Ok(image)) = item.get() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        Self { max_items: max_items.max(8), order: VecDeque::new(), items: HashMap::new(), arrivals: HashMap::new(), failed: HashMap::new() }
    }
}

/// Paints `image` covering `bounds` (CSS `object-fit: cover`), enlarged by `zoom` around its center, with
/// the corners of `bounds` rounded whatever the zoom.
pub fn paint_cover(bounds: Bounds<Pixels>, image: &Arc<RenderImage>, corners: Corners<Pixels>, zoom: f32, window: &mut Window) {
    let size = image.size(0);
    let (iw, ih) = (size.width.0 as f32, size.height.0 as f32);
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if iw <= 0. || ih <= 0. || w <= 0. || h <= 0. {
        return;
    }
    let k = (w / iw).max(h / ih) * zoom;
    let (pw, ph) = (iw * k, ih * k);
    let origin = point(bounds.origin.x + px((w - pw) / 2.), bounds.origin.y + px((h - ph) / 2.));
    let _ = window.paint_image(bounds, Bounds::new(origin, gpui::size(px(pw), px(ph))), corners, image.clone(), 0, false);
}

impl ImageCache for CoverCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = hash(resource);
        if let Some(item) = self.items.get(&key) {
            if let Some(pos) = self.order.iter().rposition(|k| *k == key) {
                self.order.remove(pos);
            }
            self.order.push_back(key);
            let result = item.use_image(window);
            if !matches!(result, Some(Err(_))) {
                return result;
            }
            if self.failed.entry(key).or_insert_with(Instant::now).elapsed() < TRY_AGAIN {
                return result;
            }
            self.order.pop_back();
            self.items.remove(&key);
            self.failed.remove(&key);
        }
        while self.items.len() >= self.max_items {
            let Some(old) = self.order.pop_front() else { break };
            self.arrivals.remove(&old);
            self.failed.remove(&old);
            if let Some(item) = self.items.remove(&old) {
                if let Some(Ok(image)) = item.get() {
                    cx.drop_image(image, Some(window));
                }
            }
        }
        let item = ImageCacheItem::new(resource, cx);
        let result = item.use_image(window);
        self.items.insert(key, item);
        self.order.push_back(key);
        result
    }
}
