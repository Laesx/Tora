//! Covers: the CDN size rule from `src/lib/covers.ts`, an HTTP client limited to the covers' hosts that keeps
//! what it downloads on disk ([`Files`]), and one bounded store of decoded pictures for the whole app.
//!
//! GPUI 0.3.0's `img(url)` without an image cache goes through the window's asset cache, which keeps
//! every decoded picture (RAM and GPU texture) until the app quits (limusic D51). Inside
//! `image_cache(shared(cx))` the loads skip that cache. A decoded picture takes its full size twice, in RAM and
//! as a GPU texture, so every view shares the one [`CoverCache`]: past [`DECODED`] bytes the pictures not drawn
//! for the longest go (`cx.drop_image`) and decode again from disk when they are needed.
//!
//! Downloading and decoding are apart: a cover scrolled past is still downloaded, to disk ([`Downloads`]), but
//! what was going to decode it is dropped ([`CoverCache::frame_end`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::anyhow;
use gpui::http_client::{http::HeaderValue, AsyncBody, HttpClient, Request, Response, Url};
use gpui::{
    hash, point, App, AppContext as _, Bounds, Corners, Entity, Global, ImageCache, ImageCacheError,
    EntityId, ImageCacheItem, Pixels, RenderImage, Resource, SharedString, Window,
};

use super::downloads::{Answer, Downloads};
use crate::ui::scale::{dp, px};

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

/// Downloaded pictures on disk. Past `LIMIT` the ones not used for the longest go, at the next start.
pub(super) struct Files {
    dir: PathBuf,
}

impl Files {
    /// Covers are about 75 KB each: a list of 2,000 takes 140 MB, the rest is for browsing
    const LIMIT: u64 = 1024 * 1024 * 1024;

    pub(super) fn open(dir: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    /// FNV-1a: the same name on every start
    fn path(&self, url: &str) -> PathBuf {
        let key = url.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
        self.dir.join(format!("{key:016x}"))
    }

    pub(super) fn get(&self, url: &str) -> Option<bytes::Bytes> {
        let path = self.path(url);
        let data = std::fs::read(&path).ok().filter(|d| !d.is_empty())?;
        // Its date says when it was last used, to the day
        let used = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if used.and_then(|at| at.elapsed().ok()).is_some_and(|ago| ago > Duration::from_secs(86_400)) {
            let _ = std::fs::File::options().write(true).open(&path).and_then(|f| f.set_modified(SystemTime::now()));
        }
        Some(data.into())
    }

    pub(super) fn put(&self, url: &str, data: &[u8]) -> std::io::Result<()> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let part = self.dir.join(format!("{}-{n}.part", std::process::id()));
        std::fs::write(&part, data)?;
        std::fs::rename(&part, self.path(url)).inspect_err(|_| drop(std::fs::remove_file(&part)))
    }

    /// Down to three quarters of `limit`. Only files it wrote itself.
    fn tidy(dir: &Path, limit: u64) -> std::io::Result<()> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(dir)?.flatten() {
            let (name, Ok(meta)) = (entry.file_name(), entry.metadata()) else { continue };
            let Some(name) = name.to_str().filter(|_| meta.is_file()) else { continue };
            let left_over = name.ends_with(".part");
            if left_over || (name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit())) {
                let used = if left_over { SystemTime::UNIX_EPOCH } else { meta.modified()? };
                files.push((used, meta.len(), entry.path(), left_over));
            }
        }
        let mut size: u64 = files.iter().map(|f| f.1).sum();
        let goal = if size > limit { limit / 4 * 3 } else { u64::MAX };
        files.sort();
        for (_, len, path, left_over) in files {
            if left_over || size > goal {
                std::fs::remove_file(path)?;
                size -= len;
            }
        }
        Ok(())
    }
}

pub struct CoverHttp {
    downloads: Arc<Downloads>,
    runtime: tokio::runtime::Handle,
    /// Without it (the folder can't be written) covers are downloaded each time
    files: Option<Arc<Files>>,
}

impl CoverHttp {
    pub fn new(dir: PathBuf, runtime: tokio::runtime::Handle) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent("Tora")
            .timeout(std::time::Duration::from_secs(20))
            .build()?;
        let files = Files::open(dir)
            .inspect_err(|e| log::warn!(target: "app", "covers can't be kept on disk: {e}"))
            .ok()
            .map(Arc::new);
        if let Some(files) = files.clone() {
            runtime.spawn_blocking(move || {
                if let Err(e) = Files::tidy(&files.dir, Files::LIMIT) {
                    log::warn!(target: "app", "old covers could not be removed: {e}");
                }
            });
        }
        let fetch = Box::new(move |url: String| -> futures::future::BoxFuture<'static, Answer> {
            let client = client.clone();
            Box::pin(async move {
                let get = async {
                    let resp = client.get(&url).send().await?;
                    Ok::<_, reqwest::Error>((resp.status().as_u16(), resp.bytes().await?))
                };
                get.await.map_err(|e| e.to_string())
            })
        });
        let downloads = Downloads::new(files.clone(), runtime.clone(), fetch);
        Ok(Self { downloads, runtime, files })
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
        let (downloads, files) = (self.downloads.clone(), self.files.clone());
        // On its own, so that a cover scrolled past before this has run is still asked for
        let found = self.runtime.spawn(async move {
            if let Some(files) = files {
                let of = url.clone();
                if let Some(data) = tokio::task::spawn_blocking(move || files.get(&of)).await? {
                    return anyhow::Ok(Found::Here(data));
                }
            }
            Ok(Found::Coming(downloads.ask(&url)))
        });
        // Dropping this (a cover scrolled past) lets go of the answer, not of the download
        Box::pin(async move {
            let (status, data) = match found.await?? {
                Found::Here(data) => (200, data),
                Found::Coming(answer) => answer.await?.map_err(|e| anyhow!(e))?,
            };
            response(status, data)
        })
    }
}

enum Found {
    Here(bytes::Bytes),
    Coming(futures::channel::oneshot::Receiver<Answer>),
}

// ---------------------------------------------------------------------------------------------------
// Decoded pictures

/// What decoded pictures may take in RAM, and about as much again as textures: around a hundred covers.
const DECODED: usize = 32 * 1024 * 1024;

/// A picture drawn this recently is on screen: it stays, whatever the size. Without that, a board with more
/// covers than fit would load them in circles.
const ON_SCREEN: Duration = Duration::from_millis(400);

/// How often what has arrived is looked over.
const SWEEP: Duration = Duration::from_millis(100);

/// The view of a picture that arrived is drawn at once. One not drawn for this many sweeps is off screen.
const UNSEEN: u8 = 3;

/// How long until a cover that couldn't be loaded is tried again, the next time it is drawn.
const TRY_AGAIN: Duration = Duration::from_secs(30);

/// How long a cover that arrived late takes to fade in.
const ARRIVE: f32 = 0.22;

/// One that arrives sooner than this (from disk) just shows.
const AT_ONCE: Duration = Duration::from_millis(90);

struct Picture {
    load: ImageCacheItem,
    /// Decoded; 0 until it is
    bytes: usize,
    asked: Instant,
    drawn: Instant,
    /// When it was first drawn decoded
    came: Option<Instant>,
    failed: Option<Instant>,
    /// Until it is drawn decoded: the views that asked for it, each with the frame it last did
    asking: Vec<(EntityId, u64)>,
    /// Sweeps since it arrived without being drawn
    unseen: u8,
}

/// The decoded pictures; what falls out gives its RAM and GPU texture back (`cx.drop_image`).
#[derive(Default)]
pub struct CoverCache {
    items: HashMap<u64, Picture>,
    bytes: usize,
    /// Frames that drew a picture while one was loading
    frame: u64,
    in_frame: bool,
    sweeping: bool,
    /// The frame each view last drew a picture in
    drew: HashMap<EntityId, u64>,
}

struct Shared(Entity<CoverCache>);

impl Global for Shared {}

/// Once, before the first window.
pub fn init(cx: &mut App) {
    let covers = cx.new(|_| CoverCache::default());
    cx.set_global(Shared(covers));
}

/// The one store every view loads its pictures through.
pub fn shared(cx: &App) -> Entity<CoverCache> {
    cx.global::<Shared>().0.clone()
}

/// A cover to paint now: the picture (once it is decoded) and how far it has faded in.
pub struct Cover {
    pub image: Option<Arc<RenderImage>>,
    pub alpha: f32,
}

fn key_of(url: &str) -> (u64, Resource) {
    let resource = Resource::Uri(SharedString::from(url.to_string()).into());
    (hash(&resource), resource)
}

/// The pictures to let go, those not drawn for the longest first, until `bytes` is back under `limit`.
fn surplus(pictures: impl Iterator<Item = (u64, usize, Duration)>, mut bytes: usize, limit: usize) -> Vec<u64> {
    let mut idle: Vec<_> = pictures.filter(|(_, size, ago)| *size > 0 && *ago > ON_SCREEN).collect();
    idle.sort_by_key(|(_, _, ago)| std::cmp::Reverse(*ago));
    let mut out = Vec::new();
    for (key, size, _) in idle {
        if bytes <= limit {
            break;
        }
        bytes -= size;
        out.push(key);
    }
    out
}

/// Whether every view that asked was drawn again without it: it was scrolled past. A view that wasn't drawn
/// again still shows its place.
fn passed(asking: &[(EntityId, u64)], drew: &HashMap<EntityId, u64>) -> bool {
    asking.iter().all(|(view, asked)| drew.get(view).is_some_and(|last| last > asked))
}

impl CoverCache {
    /// Once all of a frame is drawn: lets go of what was loading for a place it scrolled past.
    fn frame_end(&mut self, cx: &mut App) {
        self.in_frame = false;
        self.frame += 1;
        let loading = self.items.iter().filter(|(_, p)| p.came.is_none() && p.failed.is_none());
        let gone: Vec<u64> = loading.filter(|(_, p)| passed(&p.asking, &self.drew)).map(|(key, _)| *key).collect();
        for key in gone {
            self.remove(key, None, cx);
        }
    }

    /// Lets go of what arrived for a view that is gone. Nothing else would: only drawing a picture counts it.
    /// Says whether anything is left to look over.
    fn sweep(&mut self, cx: &mut App) -> bool {
        let (mut gone, mut left) = (Vec::new(), false);
        for (key, picture) in &mut self.items {
            if picture.came.is_some() || picture.failed.is_some() {
                continue;
            }
            match picture.load.get() {
                Some(Err(_)) => {
                    picture.failed = Some(Instant::now());
                    continue;
                }
                Some(Ok(_)) => picture.unseen += 1,
                None => {}
            }
            if picture.unseen >= UNSEEN {
                gone.push(*key);
            } else {
                left = true;
            }
        }
        for key in gone {
            self.remove(key, None, cx);
        }
        self.sweeping = left;
        left
    }

    fn keep_sweeping(&mut self, cx: &mut App) {
        if std::mem::replace(&mut self.sweeping, true) {
            return;
        }
        cx.spawn(async move |cx| loop {
            cx.background_executor().timer(SWEEP).await;
            if !cx.update(|cx| shared(cx).update(cx, |covers, cx| covers.sweep(cx))) {
                break;
            }
        })
        .detach();
    }

    /// The cover at `url`. One that has to be downloaded first fades in; one that is ready shows at once. The
    /// view asking is drawn again when it arrives.
    pub fn cover(&mut self, url: &str, window: &mut Window, cx: &mut App) -> Cover {
        if url.is_empty() {
            return Cover { image: None, alpha: 0. };
        }
        let (key, resource) = key_of(url);
        let image = self.load(&resource, window, cx).and_then(|r| r.ok());
        let alpha = match (&image, self.items.get(&key)) {
            (Some(_), Some(Picture { came: Some(came), asked, .. })) if *came - *asked > AT_ONCE => {
                let t = (came.elapsed().as_secs_f32() / ARRIVE).min(1.);
                1. - (1. - t) * (1. - t)
            }
            (Some(_), _) => 1.,
            (None, _) => 0.,
        };
        Cover { image, alpha }
    }

    /// What the decoded pictures take in RAM.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The cover at `url` if it is decoded already.
    pub fn ready(&self, url: &str) -> Option<Arc<RenderImage>> {
        self.items.get(&key_of(url).0)?.load.get()?.ok()
    }

    /// Lets everything go: no window shows any of it.
    pub fn clear(&mut self, cx: &mut App) {
        for key in self.items.keys().copied().collect::<Vec<_>>() {
            self.remove(key, None, cx);
        }
        self.drew.clear();
    }

    fn remove(&mut self, key: u64, window: Option<&mut Window>, cx: &mut App) {
        let Some(picture) = self.items.remove(&key) else { return };
        self.bytes -= picture.bytes;
        if let Some(Ok(image)) = picture.load.get() {
            cx.drop_image(image, window);
        }
    }

    fn trim(&mut self, window: &mut Window, cx: &mut App) {
        if self.bytes <= DECODED {
            return;
        }
        let pictures = self.items.iter().map(|(key, p)| (*key, p.bytes, p.drawn.elapsed()));
        for key in surplus(pictures, self.bytes, DECODED) {
            self.remove(key, Some(&mut *window), cx);
        }
    }
}

/// Paints `image` covering `bounds` (CSS `object-fit: cover`), enlarged by `zoom` around its center, with
/// the corners of `bounds` rounded whatever the zoom.
pub fn paint_cover(bounds: Bounds<Pixels>, image: &Arc<RenderImage>, corners: Corners<Pixels>, zoom: f32, window: &mut Window) {
    let size = image.size(0);
    let (iw, ih) = (size.width.0 as f32, size.height.0 as f32);
    let (w, h) = (dp(bounds.size.width), dp(bounds.size.height));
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
        if self.items.get(&key).and_then(|p| p.failed).is_some_and(|at| at.elapsed() >= TRY_AGAIN) {
            self.remove(key, Some(&mut *window), cx);
        }
        let now = Instant::now();
        let picture = self.items.entry(key).or_insert_with(|| Picture {
            load: ImageCacheItem::new(resource, cx),
            bytes: 0,
            asked: now,
            drawn: now,
            came: None,
            failed: None,
            asking: Vec::new(),
            unseen: 0,
        });
        picture.drawn = now;
        let view = window.current_view();
        self.drew.insert(view, self.frame);
        let loading = picture.came.is_none() && picture.failed.is_none();
        if loading {
            picture.asking.retain(|(v, _)| *v != view);
            picture.asking.push((view, self.frame));
        }
        let result = picture.load.use_image(window);
        match &result {
            Some(Ok(image)) if picture.came.is_none() => {
                picture.came = Some(now);
                picture.asking = Vec::new();
                picture.bytes = (0..image.frame_count()).filter_map(|i| image.as_bytes(i)).map(<[u8]>::len).sum();
                self.bytes += picture.bytes;
                self.trim(window, cx);
            }
            Some(Err(_)) => {
                picture.failed.get_or_insert(now);
            }
            _ => {}
        }
        if loading {
            self.keep_sweeping(cx);
        }
        if self.sweeping && !std::mem::replace(&mut self.in_frame, true) {
            cx.defer(|cx| shared(cx).update(cx, |covers, cx| covers.frame_end(cx)));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_unused_go_first_and_what_is_on_screen_stays() {
        let s = Duration::from_secs;
        let pictures = [(1, 10, s(9)), (2, 10, s(0)), (3, 10, s(30)), (4, 10, s(5))];
        assert_eq!(surplus(pictures.into_iter(), 40, 40), Vec::<u64>::new());
        assert_eq!(surplus(pictures.into_iter(), 40, 25), vec![3, 1]);
        assert_eq!(surplus(pictures.into_iter(), 40, 0), vec![3, 1, 4]);
    }

    #[test]
    fn only_a_view_drawn_again_without_it_passed_a_cover() {
        let [list, page] = [1u64, 2].map(EntityId::from);
        let drew = |l, p| HashMap::from([(list, l), (page, p)]);
        // Drawn with it in the last frame, and a view that stands still
        assert!(!passed(&[(list, 5)], &drew(5, 9)));
        assert!(passed(&[(list, 5)], &drew(6, 5)));
        assert!(!passed(&[(list, 5), (page, 5)], &drew(6, 5)));
        assert!(passed(&[(list, 5), (page, 5)], &drew(6, 7)));
    }

    #[test]
    fn covers_are_kept_on_disk_up_to_a_limit() {
        let dir = std::env::temp_dir().join(format!("tora-covers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let files = Files::open(dir.clone()).unwrap();
        for (i, url) in ["a", "b", "c", "d"].iter().enumerate() {
            files.put(url, &[i as u8; 100]).unwrap();
            let used = SystemTime::now() - Duration::from_secs(1000 - i as u64 * 100);
            std::fs::File::options().write(true).open(files.path(url)).unwrap().set_modified(used).unwrap();
        }
        std::fs::write(dir.join("notes.txt"), [0; 500]).unwrap();
        std::fs::write(dir.join("1-1.part"), [0; 5]).unwrap();
        assert_eq!(files.get("c").unwrap().as_ref(), [2; 100]);
        assert!(files.get("e").is_none());
        Files::tidy(&dir, 1000).unwrap();
        assert!(files.get("a").is_some() && !dir.join("1-1.part").exists());
        Files::tidy(&dir, 300).unwrap();
        assert!(files.get("a").is_none() && files.get("b").is_none());
        assert!(files.get("c").is_some() && files.get("d").is_some());
        assert!(dir.join("notes.txt").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
