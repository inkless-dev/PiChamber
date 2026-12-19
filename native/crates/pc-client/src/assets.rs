//! Icon assets: project icons (sidebar) and provider logos (assistant
//! message footer, model picker).
//!
//! The UI thread only calls the non-blocking `peek_*` methods and turns the
//! returned [`Asset`] bytes into GPUI images; the blocking `project_icon` and
//! `provider_logo` calls run on [`crate::Workers`]. After a worker call
//! finishes, the UI re-peeks (results live in the cache, not only in the
//! return value; a call that finds a fetch already in flight returns the
//! current entry at once).
//!
//! # Project icons
//!
//! Mirrors `packages/ui/src/lib/projectIcon.ts` and
//! `GET /api/fs/project-icon?directory=` (`server/lib/fs/routes.js`,
//! `project-icon.js`):
//!
//! - Key: server base URL + directory (trimmed, trailing `/` and `\`
//!   dropped unless it is the whole path). React keys by runtime + directory.
//! - 200 with an `image/*` body: found, fresh for 10 minutes
//!   ([`PROJECT_ICON_POLICY`]). 204, an empty body or a non-image type: no
//!   icon (the UI draws the letter mark), fresh for 60 s.
//! - Any other answer or a network error is a failure, not proof the
//!   project has no icon: the previous icon (if any) is kept, and the entry
//!   becomes due again after 2 s, 5 s, 15 s, then 60 s for later failures.
//!   [`Peek::retry_in`] reports the first three so the UI can schedule the
//!   automatic retries React runs with `setTimeout`.
//! - At most 200 entries in memory, least recently used evicted first.
//! - The server answers `Cache-Control: no-store` with an Express weak
//!   `ETag`; React has no persistent cache and fetches each icon once per
//!   page session. Here icons also persist on disk: a disk entry is shown at
//!   once but is stale, so the first call in a session revalidates it with
//!   `If-None-Match` (the server answers 304 when unchanged).
//!
//! # Provider logos
//!
//! Mirrors `packages/ui/src/hooks/useProviderLogo.ts`:
//!
//! - [`logo_candidates`] builds the same candidate list (lowercase, strip
//!   `models.`/`provider.`, aliases such as `claude` -> `anthropic`, `codex`
//!   -> `openai`, then compact/primary/base ids).
//! - The first candidate with a bundled logo
//!   (`packages/ui/src/assets/provider-logos/*.svg`, compiled in) wins, with
//!   no network. Otherwise `https://models.dev/logos/<first candidate>.svg`
//!   (only the first candidate, like React). models.dev answers unknown ids
//!   with a generic logo (200), which React shows, so we return it too.
//! - Bodies up to 512 KiB, 10 s deadline, no `Authorization` header and no
//!   redirects. models.dev sends `max-age=0, must-revalidate` with a strong
//!   `ETag`; the browser keeps a logo for the page session and revalidates
//!   on the next load. Here a fetched logo is fresh for 24 h in memory and
//!   revalidated with `If-None-Match` after that or after a restart.
//! - A failure (network, 5xx) gives `None` for 60 s (React switches the
//!   image to "no logo" until the component remounts); a 404 gives `None`
//!   for 10 minutes. Deviation: when a revalidation fails, a logo already
//!   fetched (or on disk) keeps showing instead of disappearing.
//!
//! # Formats
//!
//! [`AssetKind`] comes from magic bytes first, then the `Content-Type`. ICO
//! files are converted to PNG (largest frame, through the `ico` crate), so
//! the UI only sees SVG, PNG, JPEG, WebP, GIF, or `Other(mime)` for an
//! `image/*` type it may not decode (BMP, AVIF). SVG bodies must start with
//! `<svg`, `<?xml`, `<!--` or `<!DOCTYPE` and contain `<svg`. Oversized
//! bodies, corrupt raster data and failed ICO conversions count as "no
//! icon" (React's `<img onError>` falls back to the mark the same way).

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::ClientError;
use crate::http::{BytesResponse, CONNECT_TIMEOUT, CallOptions, HttpClient, build_agent};

/// The server's `MAX_ICON_BYTES` (`project-icon.js`).
pub const PROJECT_ICON_LIMIT: u64 = 1024 * 1024;
/// Remote logo body limit.
pub const LOGO_LIMIT: u64 = 512 * 1024;
/// Remote logo deadline.
pub const LOGO_TIMEOUT: Duration = Duration::from_secs(10);
/// Default models.dev logo origin; see [`AssetCache::with_logo_base`].
pub const MODELS_DEV_LOGOS: &str = "https://models.dev/logos";
/// `CACHE_CAPACITY` in `projectIcon.ts`; also used for logos.
pub const MEMORY_CAPACITY: usize = 200;
/// Disk entries older than this are deleted by [`AssetCache::load_disk`].
pub const DISK_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// At most this many files pairs stay on disk after [`AssetCache::load_disk`].
pub const DISK_CAPACITY: usize = 1000;

/// Freshness rules for one asset class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// An asset was found.
    pub found_ttl: Duration,
    /// The server answered: no asset (204, 404 for logos, unusable body).
    pub none_ttl: Duration,
    /// Delays after the 1st, 2nd, ... consecutive failure; each one is an
    /// automatic retry ([`Peek::retry_in`]).
    pub failure_delays: &'static [Duration],
    /// Delay after failures past `failure_delays` (no automatic retry).
    pub failure_ttl: Duration,
}

/// `FOUND_TTL_MS`, `RETRY_TTL_MS`, `FAILURE_RETRY_DELAYS_MS` (projectIcon.ts).
pub const PROJECT_ICON_POLICY: Policy = Policy {
    found_ttl: Duration::from_secs(10 * 60),
    none_ttl: Duration::from_secs(60),
    failure_delays: &[
        Duration::from_secs(2),
        Duration::from_secs(5),
        Duration::from_secs(15),
    ],
    failure_ttl: Duration::from_secs(60),
};

/// See the module docs.
pub const LOGO_POLICY: Policy = Policy {
    found_ttl: Duration::from_secs(24 * 60 * 60),
    none_ttl: Duration::from_secs(10 * 60),
    failure_delays: &[],
    failure_ttl: Duration::from_secs(60),
};

// ---------------------------------------------------------------------------
// Kinds

/// Image format of an [`Asset`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AssetKind {
    Svg,
    Png,
    Jpeg,
    Webp,
    Gif,
    /// Only from [`AssetKind::sniff`]; cached assets are converted to PNG.
    Ico,
    /// Another `image/*` type (BMP, AVIF, ...), lowercased mime.
    Other(String),
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

impl AssetKind {
    /// From a `Content-Type` value (parameters ignored).
    pub fn from_content_type(content_type: &str) -> Option<Self> {
        let mime = content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        Some(match mime.as_str() {
            "image/svg+xml" => Self::Svg,
            "image/png" | "image/apng" => Self::Png,
            "image/jpeg" | "image/jpg" | "image/pjpeg" => Self::Jpeg,
            "image/webp" => Self::Webp,
            "image/gif" => Self::Gif,
            "image/x-icon" | "image/vnd.microsoft.icon" | "image/ico" | "image/icon" => Self::Ico,
            other if other.starts_with("image/") && other.len() > "image/".len() => {
                Self::Other(other.to_owned())
            }
            _ => return None,
        })
    }

    /// From magic bytes (and the cheap SVG check).
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(PNG_MAGIC) {
            Some(Self::Png)
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else if bytes.len() >= 6
            && bytes[..4] == [0, 0, 1, 0]
            && u16::from_le_bytes([bytes[4], bytes[5]]) > 0
        {
            Some(Self::Ico)
        } else if looks_like_svg(bytes) {
            Some(Self::Svg)
        } else {
            None
        }
    }

    /// Magic bytes first, then the content type. A raster or SVG content
    /// type whose body does not match is `None` (corrupt); an unknown
    /// `image/*` type is `Other`.
    pub fn detect(content_type: Option<&str>, bytes: &[u8]) -> Option<Self> {
        if let Some(kind) = Self::sniff(bytes) {
            return Some(kind);
        }
        match content_type.and_then(Self::from_content_type) {
            Some(Self::Other(mime)) => Some(Self::Other(mime)),
            _ => None,
        }
    }

    /// The mime type.
    pub fn mime(&self) -> &str {
        match self {
            Self::Svg => "image/svg+xml",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
            Self::Ico => "image/x-icon",
            Self::Other(mime) => mime,
        }
    }

    fn from_mime(mime: &str) -> Self {
        Self::from_content_type(mime).unwrap_or_else(|| Self::Other(mime.to_owned()))
    }
}

/// Cheap SVG check: after a BOM and whitespace the body starts with
/// `<svg`, `<?xml`, `<!--` or `<!DOCTYPE`, and contains `<svg`.
pub fn looks_like_svg(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let head = &bytes[start..];
    let starts = |prefix: &[u8]| {
        head.len() >= prefix.len() && head[..prefix.len()].eq_ignore_ascii_case(prefix)
    };
    if !(starts(b"<svg") || starts(b"<?xml") || starts(b"<!--") || starts(b"<!doctype")) {
        return false;
    }
    head.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg"))
}

/// Image bytes ready for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    /// Never [`AssetKind::Ico`] (converted to PNG).
    pub kind: AssetKind,
    pub bytes: Arc<[u8]>,
}

impl Asset {
    /// Validate and normalize a fetched body. `require_image_type` mirrors
    /// projectIcon.ts (`blob.type.startsWith('image/')`).
    pub fn from_body(
        content_type: Option<&str>,
        body: &[u8],
        require_image_type: bool,
    ) -> Option<Self> {
        if body.is_empty() {
            return None;
        }
        if require_image_type && !content_type.is_some_and(|t| t.starts_with("image/")) {
            return None;
        }
        let kind = AssetKind::detect(content_type, body)?;
        match kind {
            AssetKind::Ico => ico_to_png(body).map(|png| Self {
                kind: AssetKind::Png,
                bytes: png.into(),
            }),
            kind => Some(Self {
                kind,
                bytes: body.into(),
            }),
        }
    }
}

/// The largest frame of an ICO file as PNG bytes.
pub fn ico_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let dir = ico::IconDir::read(Cursor::new(bytes)).ok()?;
    let mut entries: Vec<_> = dir.entries().iter().collect();
    entries.sort_by_key(|e| {
        std::cmp::Reverse((
            u64::from(e.width()) * u64::from(e.height()),
            e.bits_per_pixel(),
        ))
    });
    for entry in entries {
        if entry.is_png() && entry.data().starts_with(PNG_MAGIC) {
            return Some(entry.data().to_vec());
        }
        let Ok(image) = entry.decode() else { continue };
        let mut out = Vec::new();
        if image.write_png(&mut out).is_ok() {
            return Some(out);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Keys

/// FNV-1a, 128 bit: stable across Rust releases and platforms.
pub fn fnv1a128(bytes: &[u8]) -> u128 {
    const OFFSET: u128 = 0x6c62272e07bb014262b821756295c58d;
    const PRIME: u128 = 0x0000000001000000000000000000013B;
    bytes.iter().fold(OFFSET, |hash, b| {
        (hash ^ u128::from(*b)).wrapping_mul(PRIME)
    })
}

/// `normalizeDirectory` (projectIcon.ts).
pub fn normalize_directory(directory: &str) -> Option<&str> {
    let trimmed = directory.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() > 1 {
        let stripped = trimmed.trim_end_matches(['/', '\\']);
        // JS keeps "" here (`"//".replace(...)` is ""); a root path is
        // more useful, and the server rejects "" anyway.
        return Some(if stripped.is_empty() {
            &trimmed[..1]
        } else {
            stripped
        });
    }
    Some(trimmed)
}

/// Cache key for a project icon. The base URL has no trailing slash
/// ([`HttpClient::base_url`]).
pub fn project_icon_key(base_url: &str, directory: &str) -> String {
    format!(
        "project\u{0}{}\u{0}{}",
        base_url.trim_end_matches('/'),
        directory
    )
}

/// Cache key for a remote logo.
pub fn logo_key(url: &str) -> String {
    format!("logo\u{0}{url}")
}

/// File stem for a cache key.
pub fn disk_name(key: &str) -> String {
    format!("{:032x}", fnv1a128(key.as_bytes()))
}

// ---------------------------------------------------------------------------
// Provider logos

/// Bundled logos: `packages/ui/src/assets/provider-logos/*.svg`.
macro_rules! bundled {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!(
            "../../../../packages/ui/src/assets/provider-logos/", $name, ".svg"
        )) as &[u8])),*]
    };
}

/// `(id, svg)` for every bundled logo, ids lowercase.
pub const BUNDLED_LOGOS: &[(&str, &[u8])] = bundled![
    "anthropic",
    "bailian-coding-plan",
    "cursor",
    "evroc",
    "github-copilot",
    "gocode",
    "google",
    "kimi-for-coding",
    "llmapi-detailed",
    "llmapi",
    "lmstudio",
    "minimax-cn-coding-plan",
    "minimax-coding-plan",
    "nano-gpt",
    "ollama",
    "openai",
    "openrouter",
    "wafer.ai",
    "zai-coding-plan",
    "zhipuai-coding-plan",
];

/// `LOGO_ALIAS` (useProviderLogo.ts).
const LOGO_ALIAS: &[(&str, &str)] = &[
    ("codex", "openai"),
    ("openai-codex", "openai"),
    ("openai_codex", "openai"),
    ("openai.codex", "openai"),
    ("chatgpt", "openai"),
    ("claude", "anthropic"),
    ("gemini", "google"),
    ("evroc-ai", "evroc"),
    ("evrocai", "evroc"),
    ("ollama-cloud", "ollama"),
    ("wafer-ai", "wafer.ai"),
    ("wafer", "wafer.ai"),
];

fn alias(id: &str) -> Option<&'static str> {
    LOGO_ALIAS.iter().find(|(k, _)| *k == id).map(|(_, v)| *v)
}

/// `normalizeProviderId` (useProviderLogo.ts).
pub fn normalize_provider_id(provider_id: &str) -> String {
    let lower = provider_id.to_lowercase();
    let mut id = lower.trim();
    id = id.strip_prefix("models.").unwrap_or(id);
    id = id.strip_prefix("provider.").unwrap_or(id);
    let mut out = String::with_capacity(id.len());
    let mut in_space = false;
    for c in id.chars() {
        if c.is_whitespace() {
            if !in_space {
                out.push('-');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// `buildLogoCandidates` (useProviderLogo.ts), in order, deduplicated.
pub fn logo_candidates(provider_id: &str) -> Vec<String> {
    let normalized = normalize_provider_id(provider_id);
    if normalized.is_empty() {
        return Vec::new();
    }
    let compact: String = normalized
        .chars()
        .filter(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '/' | ':'))
        .collect();
    let primary = match compact.split(['/', ':']).next() {
        Some(p) if !p.is_empty() => p.to_owned(),
        _ => compact.clone(),
    };
    let base = match primary.split(['-', '_', '.']).next() {
        Some(b) if !b.is_empty() => b.to_owned(),
        _ => primary.clone(),
    };
    let ordered = [
        alias(&compact).map(str::to_owned),
        alias(&primary).map(str::to_owned),
        alias(&base).map(str::to_owned),
        normalized.contains("codex").then(|| "openai".to_owned()),
        Some(compact),
        Some(primary),
        Some(base),
    ];
    let mut out: Vec<String> = Vec::new();
    for candidate in ordered.into_iter().flatten() {
        if !candidate.is_empty() && !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    out
}

/// Where a provider's logo comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogoSource {
    /// Bundled logo id (see [`BUNDLED_LOGOS`]).
    Bundled(&'static str),
    /// models.dev logo id (the first candidate); the URL is
    /// `<logo base>/<id>.svg`.
    Remote(String),
}

/// `resolveProviderLogoSrc`: bundled first, else the first candidate.
pub fn resolve_provider_logo(provider_id: &str) -> Option<LogoSource> {
    let candidates = logo_candidates(provider_id);
    for candidate in &candidates {
        if let Some((id, _)) = BUNDLED_LOGOS.iter().find(|(id, _)| id == candidate) {
            return Some(LogoSource::Bundled(id));
        }
    }
    candidates.into_iter().next().map(LogoSource::Remote)
}

/// A bundled logo by id.
pub fn bundled_logo(id: &str) -> Option<Asset> {
    static CACHE: OnceLock<HashMap<&'static str, Asset>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            BUNDLED_LOGOS
                .iter()
                .map(|(id, svg)| {
                    (
                        *id,
                        Asset {
                            kind: AssetKind::Svg,
                            bytes: Arc::from(*svg),
                        },
                    )
                })
                .collect()
        })
        .get(id)
        .cloned()
}

// ---------------------------------------------------------------------------
// Cache

/// Unix epoch milliseconds.
pub type WallClock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn system_clock() -> WallClock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    })
}

fn ms(d: Duration) -> u64 {
    d.as_millis() as u64
}

/// Conditional-request validators from the last 200.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Validators {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

impl Validators {
    fn is_empty(&self) -> bool {
        self.etag.is_none() && self.last_modified.is_none()
    }

    fn headers(&self) -> Vec<(&'static str, &str)> {
        let mut out = Vec::new();
        if let Some(etag) = &self.etag {
            out.push(("If-None-Match", etag.as_str()));
        }
        if let Some(date) = &self.last_modified {
            out.push(("If-Modified-Since", date.as_str()));
        }
        out
    }
}

/// What a fetch produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    /// 200 with a usable body.
    Found(Asset, Validators),
    /// 304: the cached asset is still current.
    NotModified,
    /// The server answered, but there is nothing to show.
    None,
}

impl Fetched {
    fn from_response(response: BytesResponse, require_image_type: bool) -> Self {
        if response.status == 304 {
            return Self::NotModified;
        }
        if response.oversized {
            log::warn!("pc-client: icon body over the size limit; ignored");
            return Self::None;
        }
        match Asset::from_body(
            response.content_type.as_deref(),
            &response.body,
            require_image_type,
        ) {
            Some(asset) => Self::Found(
                asset,
                Validators {
                    etag: response.etag,
                    last_modified: response.last_modified,
                },
            ),
            None => Self::None,
        }
    }
}

/// Non-blocking view of one entry, for the UI thread.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Peek {
    /// The asset to draw, or `None` for the fallback (letter mark, no logo).
    pub asset: Option<Asset>,
    /// Spawn a fetch: no entry, or it expired and none is in flight.
    pub due: bool,
    /// During the automatic failure retries: when the entry becomes due.
    /// Schedule a re-render then (React's `setTimeout`).
    pub retry_in: Option<Duration>,
}

#[derive(Debug, Clone)]
struct Entry {
    asset: Option<Asset>,
    validators: Validators,
    fetched_at: u64,
    /// 0 = stale (from disk, never fetched this session).
    expires_at: u64,
    loading: bool,
    failures: u32,
    used: u64,
}

#[derive(Default)]
struct Mem {
    entries: HashMap<String, Entry>,
    tick: u64,
}

impl Mem {
    fn touch(&mut self, key: &str) -> Option<&mut Entry> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.entries.get_mut(key)?;
        entry.used = tick;
        Some(entry)
    }

    fn insert(&mut self, key: String, mut entry: Entry, capacity: usize) {
        self.tick += 1;
        entry.used = self.tick;
        self.entries.insert(key, entry);
        while self.entries.len() > capacity {
            let Some(oldest) = self
                .entries
                .iter()
                .filter(|(_, e)| !e.loading)
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DiskMeta {
    key: String,
    mime: String,
    fetched_at: u64,
    len: usize,
    #[serde(default)]
    etag: Option<String>,
    #[serde(default)]
    last_modified: Option<String>,
}

/// Disk + memory cache for project icons and provider logos. Share one per
/// app (`Arc<AssetCache>`); every method takes `&self`.
pub struct AssetCache {
    dir: Option<PathBuf>,
    clock: WallClock,
    capacity: usize,
    logo_base: String,
    mem: Mutex<Mem>,
    agent: OnceLock<ureq::Agent>,
}

impl std::fmt::Debug for AssetCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssetCache")
            .field("dir", &self.dir)
            .field("logo_base", &self.logo_base)
            .finish_non_exhaustive()
    }
}

/// Platform cache directory for assets:
/// `%LOCALAPPDATA%\pichamber-native\cache\assets` on Windows,
/// `~/Library/Caches/pichamber-native/assets` on macOS, else
/// `$XDG_CACHE_HOME/pichamber-native/assets` (default `~/.cache`).
pub fn default_cache_dir() -> Option<PathBuf> {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    if cfg!(windows) {
        return env("LOCALAPPDATA")
            .map(|p| p.join("pichamber-native").join("cache").join("assets"));
    }
    if cfg!(target_os = "macos") {
        return env("HOME").map(|p| p.join("Library/Caches/pichamber-native/assets"));
    }
    env("XDG_CACHE_HOME")
        .or_else(|| env("HOME").map(|h| h.join(".cache")))
        .map(|p| p.join("pichamber-native").join("assets"))
}

impl AssetCache {
    /// Cache persisting under `dir` (created on first write).
    pub fn new(dir: PathBuf) -> Self {
        Self::build(Some(dir))
    }

    /// Memory-only cache.
    pub fn in_memory() -> Self {
        Self::build(None)
    }

    fn build(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            clock: system_clock(),
            capacity: MEMORY_CAPACITY,
            logo_base: MODELS_DEV_LOGOS.to_owned(),
            mem: Mutex::new(Mem::default()),
            agent: OnceLock::new(),
        }
    }

    /// Replace the clock (tests).
    pub fn with_clock(mut self, clock: WallClock) -> Self {
        self.clock = clock;
        self
    }

    /// Replace the memory capacity (tests).
    pub fn with_capacity(mut self, capacity: usize) -> Self {
        self.capacity = capacity.max(1);
        self
    }

    /// Replace the logo origin (tests), e.g. `http://127.0.0.1:9/logos`.
    pub fn with_logo_base(mut self, base: impl Into<String>) -> Self {
        self.logo_base = base.into().trim_end_matches('/').to_owned();
        self
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Mem> {
        self.mem
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    // -- project icons ----------------------------------------------------

    /// Non-blocking: what to draw for `directory` on the server at
    /// `base_url` now, and whether to spawn [`Self::project_icon`].
    pub fn peek_project_icon(&self, base_url: &str, directory: &str) -> Peek {
        match normalize_directory(directory) {
            Some(dir) => self.peek(&project_icon_key(base_url, dir), &PROJECT_ICON_POLICY),
            None => Peek::default(),
        }
    }

    /// Blocking: fetch (or revalidate) the project icon unless a fresh or
    /// in-flight entry exists, and return what to draw. `Ok(None)`: the
    /// project has no icon (draw the letter mark). `Err`: the request
    /// failed; the cache keeps any previous icon (see [`Self::peek_project_icon`]).
    pub fn project_icon(
        &self,
        http: &HttpClient,
        directory: &str,
    ) -> Result<Option<Asset>, ClientError> {
        let Some(dir) = normalize_directory(directory) else {
            return Ok(None);
        };
        let key = project_icon_key(http.base_url(), dir);
        self.refresh(&key, &PROJECT_ICON_POLICY, |validators| {
            let headers = validators.map(Validators::headers).unwrap_or_default();
            // No transport retry: the failure schedule is the retry policy.
            let response = http.get_bytes(
                "/api/fs/project-icon",
                &[("directory", dir)],
                &headers,
                PROJECT_ICON_LIMIT,
                CallOptions::default().no_retry(),
            )?;
            Ok(Fetched::from_response(response, true))
        })
    }

    // -- provider logos ---------------------------------------------------

    /// The models.dev URL for a remote logo id.
    pub fn logo_url(&self, id: &str) -> String {
        format!("{}/{id}.svg", self.logo_base)
    }

    /// Non-blocking: the logo for `provider_id` now. Bundled logos are
    /// always ready (`due` false).
    pub fn peek_provider_logo(&self, provider_id: &str) -> Peek {
        match resolve_provider_logo(provider_id) {
            None => Peek::default(),
            Some(LogoSource::Bundled(id)) => Peek {
                asset: bundled_logo(id),
                ..Peek::default()
            },
            Some(LogoSource::Remote(id)) => self.peek(&logo_key(&self.logo_url(&id)), &LOGO_POLICY),
        }
    }

    /// Blocking: the logo for `provider_id`. `Ok(None)`: no logo (no
    /// candidates, 404 or an unusable body).
    pub fn provider_logo(&self, provider_id: &str) -> Result<Option<Asset>, ClientError> {
        let id = match resolve_provider_logo(provider_id) {
            None => return Ok(None),
            Some(LogoSource::Bundled(id)) => return Ok(bundled_logo(id)),
            Some(LogoSource::Remote(id)) => id,
        };
        let url = self.logo_url(&id);
        self.refresh(&logo_key(&url), &LOGO_POLICY, |validators| {
            let headers = validators.map(Validators::headers).unwrap_or_default();
            let agent = self.agent.get_or_init(|| build_agent(CONNECT_TIMEOUT));
            match crate::http::fetch_bytes(agent, &url, None, &headers, LOGO_LIMIT, LOGO_TIMEOUT) {
                Ok(response) => Ok(Fetched::from_response(response, false)),
                Err(error) if matches!(error.status(), Some(404 | 410)) => Ok(Fetched::None),
                Err(error) => Err(error),
            }
        })
    }

    // -- core -------------------------------------------------------------

    fn peek(&self, key: &str, policy: &Policy) -> Peek {
        let now = self.now();
        let mut mem = self.lock();
        let Some(entry) = mem.touch(key) else {
            return Peek {
                asset: None,
                due: true,
                retry_in: None,
            };
        };
        let due = !entry.loading && entry.expires_at <= now;
        let auto_retry =
            entry.failures >= 1 && entry.failures as usize <= policy.failure_delays.len();
        Peek {
            asset: entry.asset.clone(),
            due,
            retry_in: (auto_retry && !entry.loading)
                .then(|| Duration::from_millis(entry.expires_at.saturating_sub(now))),
        }
    }

    /// Fetch unless fresh or in flight. `fetch` gets the validators to send
    /// (only when an asset is cached) and runs without the lock held.
    pub fn refresh(
        &self,
        key: &str,
        policy: &Policy,
        fetch: impl FnOnce(Option<&Validators>) -> Result<Fetched, ClientError>,
    ) -> Result<Option<Asset>, ClientError> {
        let now = self.now();
        let in_mem = self.lock().touch(key).is_some();
        let disk = if in_mem { None } else { self.read_disk(key) };
        let (validators, failures) = {
            let mut mem = self.lock();
            if mem.touch(key).is_none() {
                let entry = disk.unwrap_or(Entry {
                    asset: None,
                    validators: Validators::default(),
                    fetched_at: 0,
                    expires_at: 0,
                    loading: false,
                    failures: 0,
                    used: 0,
                });
                mem.insert(key.to_owned(), entry, self.capacity);
            }
            let entry = mem.touch(key).expect("inserted above");
            if entry.loading || entry.expires_at > now {
                return Ok(entry.asset.clone());
            }
            entry.loading = true;
            let validators = (entry.asset.is_some() && !entry.validators.is_empty())
                .then(|| entry.validators.clone());
            (validators, entry.failures)
        };

        let mut guard = LoadingGuard {
            cache: self,
            key,
            policy,
            armed: true,
        };
        let result = fetch(validators.as_ref());
        guard.armed = false;
        let now = self.now();
        let mut mem = self.lock();
        let Some(entry) = mem.touch(key) else {
            // Evicted meanwhile (only loading entries are protected, so this
            // means a concurrent clear); report the result without caching.
            return match result {
                Ok(Fetched::Found(asset, _)) => Ok(Some(asset)),
                Ok(_) => Ok(None),
                Err(error) => Err(error),
            };
        };
        entry.loading = false;
        match result {
            Ok(Fetched::Found(asset, validators)) => {
                entry.asset = Some(asset.clone());
                entry.validators = validators;
                entry.fetched_at = now;
                entry.expires_at = now + ms(policy.found_ttl);
                entry.failures = 0;
                let snapshot = entry.clone();
                drop(mem);
                self.write_disk(key, &snapshot);
                Ok(Some(asset))
            }
            Ok(Fetched::NotModified) if entry.asset.is_some() => {
                entry.fetched_at = now;
                entry.expires_at = now + ms(policy.found_ttl);
                entry.failures = 0;
                let snapshot = entry.clone();
                drop(mem);
                self.write_meta(key, &snapshot);
                Ok(snapshot.asset)
            }
            Ok(Fetched::NotModified | Fetched::None) => {
                let had = entry.asset.take().is_some();
                entry.validators = Validators::default();
                entry.fetched_at = now;
                entry.expires_at = now + ms(policy.none_ttl);
                entry.failures = 0;
                drop(mem);
                if had {
                    self.remove_disk(key);
                }
                Ok(None)
            }
            Err(error) => {
                let delay = policy
                    .failure_delays
                    .get(failures as usize)
                    .copied()
                    .unwrap_or(policy.failure_ttl);
                entry.expires_at = now + ms(delay);
                entry.failures = failures + 1;
                Err(error)
            }
        }
    }

    /// Drop every memory entry (a runtime switch does not need this: keys
    /// include the base URL).
    pub fn clear_memory(&self) {
        self.lock().entries.clear();
    }

    // -- disk -------------------------------------------------------------

    fn paths(&self, key: &str) -> Option<(PathBuf, PathBuf)> {
        let dir = self.dir.as_ref()?;
        let name = disk_name(key);
        Some((
            dir.join(format!("{name}.bin")),
            dir.join(format!("{name}.json")),
        ))
    }

    fn read_disk(&self, key: &str) -> Option<Entry> {
        let (bin, json) = self.paths(key)?;
        let meta: DiskMeta = serde_json::from_slice(&std::fs::read(json).ok()?).ok()?;
        if meta.key != key {
            return None;
        }
        Self::entry_from_disk(meta, &bin)
    }

    fn entry_from_disk(meta: DiskMeta, bin: &Path) -> Option<Entry> {
        let bytes = std::fs::read(bin).ok()?;
        if bytes.len() != meta.len || bytes.is_empty() {
            return None;
        }
        let kind = AssetKind::from_mime(&meta.mime);
        if kind == AssetKind::Ico || (kind == AssetKind::Svg && !looks_like_svg(&bytes)) {
            return None;
        }
        Some(Entry {
            asset: Some(Asset {
                kind,
                bytes: bytes.into(),
            }),
            validators: Validators {
                etag: meta.etag,
                last_modified: meta.last_modified,
            },
            fetched_at: meta.fetched_at,
            expires_at: 0,
            loading: false,
            failures: 0,
            used: 0,
        })
    }

    fn write_disk(&self, key: &str, entry: &Entry) {
        let (Some((bin, _)), Some(asset)) = (self.paths(key), entry.asset.as_ref()) else {
            return;
        };
        if let Err(error) = write_atomic(&bin, &asset.bytes) {
            log::warn!("pc-client: asset cache write failed: {error}");
            return;
        }
        self.write_meta(key, entry);
    }

    fn write_meta(&self, key: &str, entry: &Entry) {
        let (Some((_, json)), Some(asset)) = (self.paths(key), entry.asset.as_ref()) else {
            return;
        };
        let meta = DiskMeta {
            key: key.to_owned(),
            mime: asset.kind.mime().to_owned(),
            fetched_at: entry.fetched_at,
            len: asset.bytes.len(),
            etag: entry.validators.etag.clone(),
            last_modified: entry.validators.last_modified.clone(),
        };
        let encoded = serde_json::to_vec(&meta).unwrap_or_default();
        if let Err(error) = write_atomic(&json, &encoded) {
            log::warn!("pc-client: asset cache write failed: {error}");
        }
    }

    fn remove_disk(&self, key: &str) {
        if let Some((bin, json)) = self.paths(key) {
            let _ = std::fs::remove_file(json);
            let _ = std::fs::remove_file(bin);
        }
    }

    /// Blocking (run on a worker at startup): load the newest disk entries
    /// into memory as stale entries, so `peek_*` shows them before the
    /// session's first revalidation, and delete entries older than
    /// [`DISK_MAX_AGE`] or past [`DISK_CAPACITY`]. Returns the number loaded.
    pub fn load_disk(&self) -> usize {
        let Some(dir) = self.dir.as_ref() else {
            return 0;
        };
        let Ok(read) = std::fs::read_dir(dir) else {
            return 0;
        };
        let now = self.now();
        let mut metas: Vec<(DiskMeta, PathBuf, PathBuf)> = Vec::new();
        for item in read.flatten() {
            let path = item.path();
            let is_tmp = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(".tmp"));
            if is_tmp {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let bin = path.with_extension("bin");
            let meta = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<DiskMeta>(&b).ok());
            match meta {
                Some(meta)
                    if disk_name(&meta.key)
                        == path.file_stem().and_then(|s| s.to_str()).unwrap_or("") =>
                {
                    metas.push((meta, path, bin))
                }
                _ => {
                    let _ = std::fs::remove_file(&path);
                    let _ = std::fs::remove_file(&bin);
                }
            }
        }
        metas.sort_by_key(|(m, _, _)| std::cmp::Reverse(m.fetched_at));
        let mut loaded = 0;
        for (index, (meta, json, bin)) in metas.into_iter().enumerate() {
            let too_old = now.saturating_sub(meta.fetched_at) > ms(DISK_MAX_AGE);
            if too_old || index >= DISK_CAPACITY {
                let _ = std::fs::remove_file(&json);
                let _ = std::fs::remove_file(&bin);
                continue;
            }
            if loaded >= self.capacity {
                continue;
            }
            let key = meta.key.clone();
            if self.lock().entries.contains_key(&key) {
                continue;
            }
            if let Some(entry) = Self::entry_from_disk(meta, &bin) {
                let mut mem = self.lock();
                if !mem.entries.contains_key(&key) {
                    mem.insert(key, entry, self.capacity);
                    loaded += 1;
                }
            }
        }
        loaded
    }
}

/// Clears `loading` if the fetch panicked, so the entry does not stay in
/// flight forever.
struct LoadingGuard<'a> {
    cache: &'a AssetCache,
    key: &'a str,
    policy: &'a Policy,
    armed: bool,
}

impl Drop for LoadingGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let now = self.cache.now();
        if let Some(entry) = self.cache.lock().touch(self.key) {
            entry.loading = false;
            entry.expires_at = now + ms(self.policy.failure_ttl);
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!(
        "{}.tmp{}-{seq}",
        path.extension().and_then(|e| e.to_str()).unwrap_or(""),
        std::process::id()
    ));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
#[path = "assets_tests.rs"]
mod tests;
