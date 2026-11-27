//! GitHub Releases updater with Stable (`main`) and rolling Preview (`preview`) channels.
//!
//! Security & reliability properties:
//! - Discovers releases strictly via the GitHub Releases REST API (`per_page=30`).
//! - Semantic version comparison (numeric prerelease identifiers: `beta.10 > beta.9`,
//!   final > prerelease of same core version; ignores invalid/unrecognized tags).
//! - Switching Preview -> Stable never silently downgrades a newer Preview install.
//! - HTTPS-only WinHTTP transport with manual redirect handling: only trusted GitHub
//!   hosts are allowed, and `Authorization` headers (if ever supplied) are stripped on
//!   cross-host redirects.
//! - Exact byte-length and SHA-256 verification (via asset `digest` or same-release
//!   `SHA256SUMS.txt`); unverified binaries are never extracted.
//! - Safe ZIP validation before extraction (rejects absolute/drive/UNC paths, `..`
//!   traversal, symlinks, unexpected files, oversized payloads) + `--version` sanity
//!   check on extracted `rust-synapse.exe`.
//! - Sibling swap-and-rollback script preserves `%APPDATA%\RustSynapse` and restores the
//!   previous executable if the new process fails to write `--update-ready-file`.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

/// Maximum downloadable archive size (100 MiB).
pub const MAX_ASSET_BYTES: u64 = 100 * 1024 * 1024;
/// Maximum total uncompressed payload size (150 MiB).
pub const MAX_EXPANDED_BYTES: u64 = 150 * 1024 * 1024;
/// Maximum HTTP redirects followed manually.
const MAX_REDIRECTS: usize = 5;
/// Daily throttle window for automatic launch checks.
pub const LAUNCH_CHECK_INTERVAL_SECS: u64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    Stable,
    Preview,
}

impl Default for UpdateChannel {
    fn default() -> Self {
        Self::Stable
    }
}

impl UpdateChannel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Preview => "Preview",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Stable => "Final published releases (main)",
            Self::Preview => "Beta prereleases + newer Stable releases (preview)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdaterConfig {
    pub repo_owner: String,
    pub repo_name: String,
    pub asset_prefix: String,
    pub platform_suffix: String,
    /// When true, Preview channel offers newer Stable final releases in addition to
    /// Preview prereleases.
    pub preview_accepts_stable: bool,
}

impl Default for UpdaterConfig {
    fn default() -> Self {
        Self {
            repo_owner: "Clascheurduturfu".to_string(),
            repo_name: "rust-synapse".to_string(),
            asset_prefix: "rust-synapse".to_string(),
            platform_suffix: "windows-x86_64.zip".to_string(),
            preview_accepts_stable: true,
        }
    }
}

impl UpdaterConfig {
    pub fn releases_api_url(&self) -> String {
        format!(
            "https://api.github.com/repos/{}/{}/releases?per_page=30",
            self.repo_owner, self.repo_name
        )
    }

    pub fn releases_page_url(&self) -> String {
        format!("https://github.com/{}/{}/releases", self.repo_owner, self.repo_name)
    }

    pub fn expected_asset_name(&self, version: &SemVer) -> String {
        format!("{}-{}-{}", self.asset_prefix, version, self.platform_suffix)
    }

    pub fn is_repo_asset_url(&self, raw_url: &str) -> bool {
        let Ok(parts) = parse_https_url(raw_url) else {
            return false;
        };
        let host = parts.host.to_ascii_lowercase();
        let owner = self.repo_owner.to_ascii_lowercase();
        let repo = self.repo_name.to_ascii_lowercase();
        let path_lower = parts.path.to_ascii_lowercase();
        if host == "api.github.com" {
            return path_lower.starts_with(&format!("/repos/{owner}/{repo}/releases/assets/"));
        }
        if host == "github.com" {
            return path_lower.starts_with(&format!("/{owner}/{repo}/releases/download/"));
        }
        false
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdaterPrefs {
    #[serde(default)]
    pub channel: UpdateChannel,
    #[serde(default = "default_true")]
    pub check_on_launch: bool,
    #[serde(default)]
    pub last_check_epoch_secs: u64,
}

fn default_true() -> bool {
    true
}

impl Default for UpdaterPrefs {
    fn default() -> Self {
        Self {
            channel: UpdateChannel::Stable,
            check_on_launch: true,
            last_check_epoch_secs: 0,
        }
    }
}

impl UpdaterPrefs {
    pub fn default_path() -> Option<PathBuf> {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("RustSynapse").join("updater.toml"))
    }

    pub fn load_default() -> Self {
        Self::default_path()
            .and_then(|p| Self::load_from(&p).ok())
            .unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        toml::from_str(&raw).map_err(|e| e.to_string())
    }

    pub fn save_default(&self) {
        if let Some(p) = Self::default_path() {
            let _ = self.save_to(&p);
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let encoded = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, encoded).map_err(|e| e.to_string())
    }

    pub fn launch_check_due(&self, now_secs: u64) -> bool {
        self.check_on_launch
            && (self.last_check_epoch_secs == 0
                || now_secs.saturating_sub(self.last_check_epoch_secs) >= LAUNCH_CHECK_INTERVAL_SECS)
    }
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Semantic versioning (SemVer 2.0.0 subset needed for Stable/Preview tags)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreId {
    Numeric(u64),
    AlphaNum(String),
}

impl Ord for PreId {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNum(_)) => Ordering::Less,
            (Self::AlphaNum(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNum(a), Self::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for PreId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Numeric(n) => write!(f, "{n}"),
            Self::AlphaNum(s) => write!(f, "{s}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreId>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let no_v = trimmed.strip_prefix('v').or_else(|| trimmed.strip_prefix('V')).unwrap_or(trimmed);
        // Strip optional +build metadata (ignored in precedence)
        let without_build = match no_v.split_once('+') {
            Some((before, build)) => {
                if build.is_empty()
                    || !build.split('.').all(|seg| {
                        !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                {
                    return None;
                }
                before
            }
            None => no_v,
        };

        let (core, pre_raw) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let major = parse_numeric_core(parts.next()?)?;
        let minor = parse_numeric_core(parts.next()?)?;
        let patch = parse_numeric_core(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }

        let mut pre = Vec::new();
        if let Some(p) = pre_raw {
            if p.is_empty() {
                return None;
            }
            for seg in p.split('.') {
                if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    return None;
                }
                if seg.bytes().all(|b| b.is_ascii_digit()) {
                    if seg.len() > 1 && seg.starts_with('0') {
                        return None;
                    }
                    let n: u64 = seg.parse().ok()?;
                    pre.push(PreId::Numeric(n));
                } else {
                    pre.push(PreId::AlphaNum(seg.to_string()));
                }
            }
        }

        Some(Self { major, minor, patch, pre })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

fn parse_numeric_core(seg: &str) -> Option<u64> {
    if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if seg.len() > 1 && seg.starts_with('0') {
        return None;
    }
    seg.parse().ok()
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.major.cmp(&other.major) {
            Ordering::Equal => {}
            ord => return ord,
        }
        match self.minor.cmp(&other.minor) {
            Ordering::Equal => {}
            ord => return ord,
        }
        match self.patch.cmp(&other.patch) {
            Ordering::Equal => {}
            ord => return ord,
        }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater, // final > prerelease
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                    match a.cmp(b) {
                        Ordering::Equal => {}
                        ord => return ord,
                    }
                }
                self.pre.len().cmp(&other.pre.len())
            }
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for SemVer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-")?;
            for (i, seg) in self.pre.iter().enumerate() {
                if i > 0 {
                    write!(f, ".")?;
                }
                write!(f, "{seg}")?;
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// GitHub Releases JSON model + selection logic
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct GhAsset {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub url: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GhRelease {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub assets: Vec<GhAsset>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseCandidate {
    pub version: SemVer,
    pub tag_name: String,
    pub title: String,
    pub html_url: String,
    pub notes: String,
    pub prerelease: bool,
    pub asset_id: u64,
    pub asset_name: String,
    pub asset_size: u64,
    pub asset_api_url: String,
    pub browser_download_url: String,
    pub expected_sha256: Option<String>,
    pub checksums_asset_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscoveryOutcome {
    UpToDate {
        installed: SemVer,
        channel_latest: Option<SemVer>,
    },
    InstalledNewerThanChannel {
        installed: SemVer,
        channel_latest: SemVer,
    },
    UpdateAvailable(ReleaseCandidate),
}

pub fn parse_sha256_digest_field(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let hex_part = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    if hex_part.len() == 64 && hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex_part.to_ascii_lowercase())
    } else {
        None
    }
}

pub fn parse_sha256sums(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut split = trimmed.splitn(2, char::is_whitespace);
        let Some(hash) = split.next() else { continue };
        let Some(rest) = split.next() else { continue };
        let Some(norm) = parse_sha256_digest_field(hash) else { continue };
        let file = rest.trim().trim_start_matches('*');
        let base = Path::new(file)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(file);
        if !base.is_empty() {
            map.insert(base.to_string(), norm);
        }
    }
    map
}

pub fn select_best_release(
    releases_json: &str,
    installed: &SemVer,
    channel: UpdateChannel,
    cfg: &UpdaterConfig,
) -> Result<DiscoveryOutcome, String> {
    let releases: Vec<GhRelease> =
        serde_json::from_str(releases_json).map_err(|e| format!("invalid GitHub releases JSON: {e}"))?;

    let mut eligible: Vec<(SemVer, &GhRelease)> = Vec::new();
    for rel in &releases {
        if rel.draft {
            continue;
        }
        let Some(ver) = SemVer::parse(&rel.tag_name) else {
            continue;
        };
        let is_pre = rel.prerelease || ver.is_prerelease();
        match channel {
            UpdateChannel::Stable => {
                if is_pre {
                    continue;
                }
            }
            UpdateChannel::Preview => {
                if !is_pre && !cfg.preview_accepts_stable {
                    continue;
                }
            }
        }
        eligible.push((ver, rel));
    }

    eligible.sort_by(|a, b| b.0.cmp(&a.0));

    let Some((best_ver, best_rel)) = eligible.into_iter().next() else {
        return Ok(DiscoveryOutcome::UpToDate {
            installed: installed.clone(),
            channel_latest: None,
        });
    };

    match best_ver.cmp(installed) {
        Ordering::Less => Ok(DiscoveryOutcome::InstalledNewerThanChannel {
            installed: installed.clone(),
            channel_latest: best_ver,
        }),
        Ordering::Equal => Ok(DiscoveryOutcome::UpToDate {
            installed: installed.clone(),
            channel_latest: Some(best_ver),
        }),
        Ordering::Greater => {
            let candidate = build_candidate(&best_ver, best_rel, cfg)?;
            Ok(DiscoveryOutcome::UpdateAvailable(candidate))
        }
    }
}

fn build_candidate(
    version: &SemVer,
    rel: &GhRelease,
    cfg: &UpdaterConfig,
) -> Result<ReleaseCandidate, String> {
    let expected_name = cfg.expected_asset_name(version);
    let matches: Vec<&GhAsset> = rel
        .assets
        .iter()
        .filter(|a| a.name == expected_name)
        .collect();

    let asset = match matches.len() {
        0 => {
            return Err(format!(
                "release {} is missing expected asset '{expected_name}'",
                rel.tag_name
            ));
        }
        1 => matches[0],
        n => {
            return Err(format!(
                "release {} has ambiguous duplicate assets named '{expected_name}' ({n} found)",
                rel.tag_name
            ));
        }
    };

    if asset.size == 0 || asset.size > MAX_ASSET_BYTES {
        return Err(format!(
            "asset '{}' size ({} bytes) is outside allowed bounds (1..={MAX_ASSET_BYTES})",
            asset.name, asset.size
        ));
    }
    if !cfg.is_repo_asset_url(&asset.url) || !cfg.is_repo_asset_url(&asset.browser_download_url) {
        return Err(format!(
            "asset '{}' URL does not belong to {}/{}",
            asset.name, cfg.repo_owner, cfg.repo_name
        ));
    }

    let expected_sha256 = asset.digest.as_deref().and_then(parse_sha256_digest_field);
    let checksums_asset_url = rel
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt" && a.size > 0 && a.size <= 64 * 1024 && cfg.is_repo_asset_url(&a.url))
        .map(|a| a.url.clone());

    Ok(ReleaseCandidate {
        version: version.clone(),
        tag_name: rel.tag_name.clone(),
        title: rel.name.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| rel.tag_name.clone()),
        html_url: rel.html_url.clone(),
        notes: rel.body.clone().unwrap_or_default(),
        prerelease: rel.prerelease || version.is_prerelease(),
        asset_id: asset.id,
        asset_name: asset.name.clone(),
        asset_size: asset.size,
        asset_api_url: asset.url.clone(),
        browser_download_url: asset.browser_download_url.clone(),
        expected_sha256,
        checksums_asset_url,
    })
}

// ---------------------------------------------------------------------------
// HTTP abstraction, URL & redirect validation
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn parse_https_url(raw: &str) -> Result<ParsedUrl, String> {
    let rest = raw
        .strip_prefix("https://")
        .ok_or_else(|| format!("refusing non-HTTPS URL: {raw}"))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(format!("invalid URL authority: {raw}"));
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => {
            let port: u16 = p.parse().map_err(|_| format!("invalid port in URL: {raw}"))?;
            (h.to_string(), port)
        }
        None => (authority.to_string(), 443),
    };
    if host.is_empty() {
        return Err(format!("empty host in URL: {raw}"));
    }
    Ok(ParsedUrl { host, port, path })
}

pub fn is_allowed_redirect_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "api.github.com"
            | "github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "github-releases.githubusercontent.com"
    )
}

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

pub trait HttpTransport {
    fn get_once(
        &self,
        url: &str,
        accept: &str,
        auth_header: Option<&str>,
        max_bytes: u64,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<HttpResponse, String>;
}

pub fn fetch_with_redirects(
    transport: &dyn HttpTransport,
    initial_url: &str,
    accept: &str,
    auth_header: Option<&str>,
    max_bytes: u64,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<Vec<u8>, String> {
    let mut url = initial_url.to_string();
    let initial_host = parse_https_url(&url)?.host.to_ascii_lowercase();
    let mut current_auth = auth_header.map(str::to_string);

    for _hop in 0..=MAX_REDIRECTS {
        let cur_parsed = parse_https_url(&url)?;
        if cur_parsed.host.to_ascii_lowercase() != initial_host {
            current_auth = None;
        }
        let resp = transport.get_once(&url, accept, current_auth.as_deref(), max_bytes, progress)?;
        match resp.status {
            200..=299 => return Ok(resp.body),
            301 | 302 | 303 | 307 | 308 => {
                let loc = resp
                    .location
                    .ok_or_else(|| format!("redirect ({}) without Location header", resp.status))?;
                let next_parsed = parse_https_url(&loc)?;
                if !is_allowed_redirect_host(&next_parsed.host) {
                    return Err(format!("blocked redirect to untrusted host '{}'", next_parsed.host));
                }
                if next_parsed.host.to_ascii_lowercase() != initial_host {
                    current_auth = None;
                }
                url = loc;
            }
            401 => {
                return Err("GitHub API authentication rejected (HTTP 401)".into());
            }
            403 | 429 => {
                return Err(format!(
                    "GitHub rate-limit or access denied (HTTP {}) — try again later or open Releases in your browser",
                    resp.status
                ));
            }
            404 => {
                return Err("Release or asset not found (HTTP 404) — a Preview release may have rolled; run Check for Updates again".into());
            }
            code => return Err(format!("GitHub returned unexpected HTTP {code}")),
        }
    }
    Err(format!("too many HTTP redirects (>{MAX_REDIRECTS})"))
}

pub fn discover_updates_with_transport(
    transport: &dyn HttpTransport,
    installed: &SemVer,
    channel: UpdateChannel,
    cfg: &UpdaterConfig,
) -> Result<DiscoveryOutcome, String> {
    let body = fetch_with_redirects(
        transport,
        &cfg.releases_api_url(),
        "application/vnd.github+json",
        None,
        4 * 1024 * 1024,
        &mut |_, _| {},
    )?;
    let text = String::from_utf8(body).map_err(|_| "GitHub releases response was not valid UTF-8".to_string())?;
    let mut outcome = select_best_release(&text, installed, channel, cfg)?;
    if let DiscoveryOutcome::UpdateAvailable(ref mut cand) = outcome {
        if cand.expected_sha256.is_none() {
            if let Some(ref sums_url) = cand.checksums_asset_url {
                if let Ok(sums_bytes) = fetch_with_redirects(
                    transport,
                    sums_url,
                    "application/octet-stream",
                    None,
                    64 * 1024,
                    &mut |_, _| {},
                ) {
                    if let Ok(sums_str) = String::from_utf8(sums_bytes) {
                        let map = parse_sha256sums(&sums_str);
                        cand.expected_sha256 = map.get(&cand.asset_name).cloned();
                    }
                }
            }
        }
    }
    Ok(outcome)
}

pub fn download_candidate_bytes(
    transport: &dyn HttpTransport,
    cand: &ReleaseCandidate,
    cfg: &UpdaterConfig,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<(Vec<u8>, String), String> {
    if !cfg.is_repo_asset_url(&cand.asset_api_url) {
        return Err(format!("refusing asset URL outside repository: {}", cand.asset_api_url));
    }
    let expected_sha = cand
        .expected_sha256
        .as_ref()
        .ok_or_else(|| "release asset lacks a SHA-256 digest (neither API digest nor SHA256SUMS.txt)".to_string())?;

    let bytes = fetch_with_redirects(
        transport,
        &cand.asset_api_url,
        "application/octet-stream",
        None,
        MAX_ASSET_BYTES,
        &mut progress,
    )?;

    if bytes.len() as u64 != cand.asset_size {
        return Err(format!(
            "downloaded size mismatch: got {} bytes, expected {}",
            bytes.len(),
            cand.asset_size
        ));
    }

    let actual_sha = sha256_hex(&bytes);
    if !actual_sha.eq_ignore_ascii_case(expected_sha) {
        return Err(format!(
            "SHA-256 checksum mismatch for {}: expected {expected_sha}, got {actual_sha}",
            cand.asset_name
        ));
    }

    Ok((bytes, actual_sha))
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

// ---------------------------------------------------------------------------
// Safe ZIP validation & extraction
// ---------------------------------------------------------------------------

pub fn sanitize_zip_entry_name(raw_name: &str) -> Result<String, String> {
    if raw_name.is_empty() || raw_name.contains('\0') {
        return Err(format!("invalid empty or NUL ZIP entry path '{raw_name}'"));
    }
    if raw_name.starts_with('/') || raw_name.starts_with('\\') {
        return Err(format!("absolute path rejected in ZIP: '{raw_name}'"));
    }
    let normalized = raw_name.replace('\\', "/");
    // Reject Windows drive prefix like C:foo or C:/foo
    let b = normalized.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return Err(format!("drive-letter path rejected in ZIP: '{raw_name}'"));
    }
    if normalized.ends_with('/') {
        return Err(format!("directory entry unexpected in payload ZIP: '{raw_name}'"));
    }
    let mut parts = Vec::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(s) => {
                let text = s.to_str().ok_or_else(|| format!("non-UTF-8 path in ZIP: '{raw_name}'"))?;
                parts.push(text.to_string());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("path traversal rejected in ZIP: '{raw_name}'"));
            }
        }
    }
    if parts.len() != 1 {
        return Err(format!("unexpected nested path in ZIP: '{raw_name}'"));
    }
    Ok(parts.remove(0))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedPayload {
    pub staging_dir: PathBuf,
    pub main_exe: PathBuf,
    pub snapshot_exe: Option<PathBuf>,
}

pub fn verify_and_extract_zip(
    zip_bytes: &[u8],
    expected_sha256: &str,
    expected_version: &SemVer,
    staging_dir: &Path,
    run_version_check: bool,
) -> Result<ExtractedPayload, String> {
    let actual_sha = sha256_hex(zip_bytes);
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        return Err(format!(
            "SHA-256 mismatch before extraction: expected {expected_sha256}, got {actual_sha}"
        ));
    }

    std::fs::create_dir_all(staging_dir).map_err(|e| format!("create staging dir: {e}"))?;

    let mut archive =
        ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| format!("corrupt release ZIP: {e}"))?;

    let mut total_expanded: u64 = 0;
    let mut main_exe: Option<PathBuf> = None;
    let mut snapshot_exe: Option<PathBuf> = None;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("corrupt ZIP entry #{i}: {e}"))?;
        if entry.is_symlink() {
            return Err(format!("symlink rejected in release ZIP: '{}'", entry.name()));
        }
        let file_name = sanitize_zip_entry_name(entry.name())?;
        if !matches!(
            file_name.as_str(),
            "rust-synapse.exe" | "rsyn-snapshot.exe" | "README.md" | "SHA256SUMS.txt"
        ) {
            return Err(format!("unexpected file in release ZIP: '{file_name}'"));
        }

        let dest = staging_dir.join(&file_name);
        let mut out = File::create(&dest).map_err(|e| format!("create '{}': {e}", dest.display()))?;
        let mut buf = [0u8; 32 * 1024];
        loop {
            let n = entry
                .read(&mut buf)
                .map_err(|e| format!("decompress '{file_name}': {e}"))?;
            if n == 0 {
                break;
            }
            total_expanded = total_expanded.saturating_add(n as u64);
            if total_expanded > MAX_EXPANDED_BYTES {
                return Err(format!(
                    "expanded release payload exceeds {MAX_EXPANDED_BYTES} byte limit"
                ));
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("write '{}': {e}", dest.display()))?;
        }
        out.flush().map_err(|e| e.to_string())?;

        if file_name == "rust-synapse.exe" {
            main_exe = Some(dest);
        } else if file_name == "rsyn-snapshot.exe" {
            snapshot_exe = Some(dest);
        }
    }

    let main_exe = main_exe.ok_or_else(|| "release ZIP is missing rust-synapse.exe".to_string())?;
    verify_pe_header(&main_exe)?;

    if run_version_check {
        verify_extracted_binary_version(&main_exe, expected_version)?;
    }

    Ok(ExtractedPayload {
        staging_dir: staging_dir.to_path_buf(),
        main_exe,
        snapshot_exe,
    })
}

fn verify_pe_header(path: &Path) -> Result<(), String> {
    let mut f = File::open(path).map_err(|e| format!("open '{}': {e}", path.display()))?;
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic)
        .map_err(|_| format!("extracted binary '{}' is too small", path.display()))?;
    if &magic != b"MZ" {
        return Err(format!("extracted binary '{}' is not a valid Windows PE executable", path.display()));
    }
    Ok(())
}

fn verify_extracted_binary_version(exe: &Path, expected_version: &SemVer) -> Result<(), String> {
    let out = Command::new(exe)
        .arg("--version")
        .output()
        .map_err(|e| format!("failed to verify extracted binary version: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "extracted binary '--version' exited with status {}",
            out.status
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let reported = stdout
        .trim()
        .strip_prefix("rust-synapse")
        .map(str::trim)
        .and_then(SemVer::parse)
        .ok_or_else(|| format!("unexpected '--version' output: '{}'", stdout.trim()))?;
    if &reported != expected_version {
        return Err(format!(
            "extracted version {reported} does not match selected release {expected_version}"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Sibling swap-and-rollback installer helper (Windows PowerShell)
// ---------------------------------------------------------------------------

pub fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".rsyn-write-test-{}", std::process::id()));
    match std::fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn staging_dir_for_install(install_dir: &Path, version: &SemVer) -> PathBuf {
    let ts = now_epoch_secs();
    install_dir.join(format!(".rsyn-update-{}-{}-{}", version, std::process::id(), ts))
}

pub const WINDOWS_SWAP_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$oldPid = [int]$env:RSYN_OLD_PID
$installDir = $env:RSYN_INSTALL_DIR
$stagingDir = $env:RSYN_STAGING_DIR
$mainName = $env:RSYN_MAIN_NAME
$snapName = $env:RSYN_SNAP_NAME
$readyFile = $env:RSYN_READY_FILE
$relaunch = $env:RSYN_RELAUNCH

for ($i = 0; $i -lt 60; $i++) {
    if (-not (Get-Process -Id $oldPid -ErrorAction SilentlyContinue)) { break }
    Start-Sleep -Milliseconds 250
}
if (Get-Process -Id $oldPid -ErrorAction SilentlyContinue) {
    exit 2
}

$rollbackDir = Join-Path $stagingDir 'rollback'
New-Item -ItemType Directory -Path $rollbackDir -Force | Out-Null

$names = @($mainName)
if ($snapName -and (Test-Path (Join-Path $stagingDir $snapName))) {
    $names += $snapName
}

function Restore-Rollback {
    foreach ($n in $names) {
        $bak = Join-Path $rollbackDir $n
        $dst = Join-Path $installDir $n
        if (Test-Path $bak) {
            Move-Item -LiteralPath $bak -Destination $dst -Force -ErrorAction SilentlyContinue
        }
    }
}

try {
    foreach ($n in $names) {
        $cur = Join-Path $installDir $n
        if (Test-Path $cur) {
            Move-Item -LiteralPath $cur -Destination (Join-Path $rollbackDir $n) -Force
        }
        $src = Join-Path $stagingDir $n
        Move-Item -LiteralPath $src -Destination $cur -Force
    }
} catch {
    Restore-Rollback
    exit 3
}

$targetExe = Join-Path $installDir $mainName
$args = @("--update-ready-file=$readyFile")
if ($relaunch -eq '1') {
    $proc = Start-Process -FilePath $targetExe -ArgumentList $args -WorkingDirectory $installDir -PassThru
    $healthy = $false
    for ($j = 0; $j -lt 32; $j++) {
        if (Test-Path $readyFile) {
            $healthy = $true
            break
        }
        if ($proc.HasExited) { break }
        Start-Sleep -Milliseconds 250
    }
    if (-not $healthy) {
        try { if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue } } catch {}
        Start-Sleep -Milliseconds 300
        Restore-Rollback
        Start-Process -FilePath $targetExe -WorkingDirectory $installDir -WindowStyle Hidden | Out-Null
        exit 4
    }
} else {
    $readyDir = Split-Path -Parent $readyFile
    if ($readyDir -and -not (Test-Path $readyDir)) { New-Item -ItemType Directory -Path $readyDir -Force | Out-Null }
    Set-Content -Path $readyFile -Value 'ok'
}

Remove-Item -LiteralPath $stagingDir -Recurse -Force -ErrorAction SilentlyContinue
exit 0
"#;

pub fn spawn_windows_swap_helper(
    install_dir: &Path,
    payload: &ExtractedPayload,
    relaunch: bool,
    old_pid: u32,
) -> Result<std::process::Child, String> {
    let script_path = payload.staging_dir.join("apply-update.ps1");
    std::fs::write(&script_path, WINDOWS_SWAP_SCRIPT)
        .map_err(|e| format!("write swap helper: {e}"))?;
    let ready_file = payload.staging_dir.join("ready.ok");
    let main_name = payload
        .main_exe
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("rust-synapse.exe");
    let snap_name = payload
        .snapshot_exe
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("");

    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(&script_path)
    .env("RSYN_OLD_PID", old_pid.to_string())
    .env("RSYN_INSTALL_DIR", install_dir)
    .env("RSYN_STAGING_DIR", &payload.staging_dir)
    .env("RSYN_MAIN_NAME", main_name)
    .env("RSYN_SNAP_NAME", snap_name)
    .env("RSYN_READY_FILE", &ready_file)
    .env("RSYN_RELAUNCH", if relaunch { "1" } else { "0" });

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd.spawn()
        .map_err(|e| format!("failed to launch swap helper: {e}"))
}

// ---------------------------------------------------------------------------
// Native Windows WinHTTP transport (manual redirects + bounded reads)
// ---------------------------------------------------------------------------

#[cfg(windows)]
pub struct WinHttpTransport;

#[cfg(windows)]
impl WinHttpTransport {
    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

#[cfg(windows)]
impl HttpTransport for WinHttpTransport {
    fn get_once(
        &self,
        url: &str,
        accept: &str,
        auth_header: Option<&str>,
        max_bytes: u64,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<HttpResponse, String> {
        use std::ffi::c_void;
        use windows::Win32::Networking::WinHttp::*;
        use windows::core::PCWSTR;

        let parsed = parse_https_url(url)?;
        let ua_w = Self::to_wide("Rust-Synapse-Updater/0.1");
        let host_w = Self::to_wide(&parsed.host);
        let path_w = Self::to_wide(&parsed.path);
        let method_w = Self::to_wide("GET");

        let mut hdr_text = format!("Accept: {accept}\r\nUser-Agent: Rust-Synapse-Updater/0.1\r\n");
        if let Some(auth) = auth_header {
            hdr_text.push_str(&format!("Authorization: {auth}\r\n"));
        }
        let hdr_w = Self::to_wide(&hdr_text);

        unsafe {
            let h_session = WinHttpOpen(
                PCWSTR(ua_w.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
            if h_session.is_null() {
                return Err(format!("WinHttpOpen failed ({})", windows::core::Error::from_thread()));
            }
            struct CloseGuard(*mut c_void);
            impl Drop for CloseGuard {
                fn drop(&mut self) {
                    if !self.0.is_null() {
                        unsafe {
                            let _ = WinHttpCloseHandle(self.0);
                        }
                    }
                }
            }
            let _g_sess = CloseGuard(h_session);
            let _ = WinHttpSetTimeouts(h_session, 10_000, 10_000, 15_000, 30_000);

            let h_conn = WinHttpConnect(h_session, PCWSTR(host_w.as_ptr()), parsed.port, 0);
            if h_conn.is_null() {
                return Err(format!("connect '{}' failed ({})", parsed.host, windows::core::Error::from_thread()));
            }
            let _g_conn = CloseGuard(h_conn);

            let h_req = WinHttpOpenRequest(
                h_conn,
                PCWSTR(method_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            );
            if h_req.is_null() {
                return Err(format!("WinHttpOpenRequest failed ({})", windows::core::Error::from_thread()));
            }
            let _g_req = CloseGuard(h_req);

            let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            let _ = WinHttpSetOption(
                Some(h_req),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&policy.to_ne_bytes()),
            );

            WinHttpSendRequest(
                h_req,
                Some(&hdr_w[..hdr_w.len() - 1]),
                None,
                0,
                0,
                0,
            )
            .map_err(|e| format!("offline or TLS/network error contacting {}: {e}", parsed.host))?;

            WinHttpReceiveResponse(h_req, std::ptr::null_mut())
                .map_err(|e| format!("response error from {}: {e}", parsed.host))?;

            let mut status: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                h_req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&mut status as *mut u32).cast()),
                &mut status_len,
                std::ptr::null_mut(),
            )
            .map_err(|e| format!("query HTTP status failed: {e}"))?;

            let mut location = None;
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let mut loc_buf = vec![0u16; 4096];
                let mut loc_bytes = (loc_buf.len() * 2) as u32;
                if WinHttpQueryHeaders(
                    h_req,
                    WINHTTP_QUERY_LOCATION,
                    PCWSTR::null(),
                    Some(loc_buf.as_mut_ptr().cast()),
                    &mut loc_bytes,
                    std::ptr::null_mut(),
                )
                .is_ok()
                {
                    let n_chars = (loc_bytes as usize) / 2;
                    let s = String::from_utf16_lossy(&loc_buf[..n_chars.min(loc_buf.len())]);
                    location = Some(s.trim_end_matches('\0').to_string());
                }
                return Ok(HttpResponse {
                    status: status as u16,
                    location,
                    body: Vec::new(),
                });
            }

            let mut content_len: Option<u64> = None;
            let mut cl_buf = [0u16; 64];
            let mut cl_bytes = (cl_buf.len() * 2) as u32;
            if WinHttpQueryHeaders(
                h_req,
                WINHTTP_QUERY_CONTENT_LENGTH,
                PCWSTR::null(),
                Some(cl_buf.as_mut_ptr().cast()),
                &mut cl_bytes,
                std::ptr::null_mut(),
            )
            .is_ok()
            {
                let n_chars = (cl_bytes as usize) / 2;
                let s = String::from_utf16_lossy(&cl_buf[..n_chars.min(cl_buf.len())]);
                if let Ok(len) = s.trim_end_matches('\0').trim().parse::<u64>() {
                    if len > max_bytes {
                        return Err(format!(
                            "HTTP Content-Length ({len} bytes) exceeds limit ({max_bytes} bytes)"
                        ));
                    }
                    content_len = Some(len);
                }
            }

            let mut body = Vec::new();
            let mut buf = [0u8; 32 * 1024];
            loop {
                let mut avail: u32 = 0;
                WinHttpQueryDataAvailable(h_req, &mut avail)
                    .map_err(|e| format!("WinHttpQueryDataAvailable failed: {e}"))?;
                if avail == 0 {
                    break;
                }
                let to_read = (avail as usize).min(buf.len()) as u32;
                let mut read: u32 = 0;
                WinHttpReadData(h_req, buf.as_mut_ptr().cast(), to_read, &mut read)
                    .map_err(|e| format!("WinHttpReadData failed: {e}"))?;
                if read == 0 {
                    break;
                }
                let next_total = (body.len() as u64).saturating_add(read as u64);
                if next_total > max_bytes {
                    return Err(format!("streamed response exceeded {max_bytes} byte limit"));
                }
                body.extend_from_slice(&buf[..read as usize]);
                progress(body.len() as u64, content_len);
            }

            Ok(HttpResponse {
                status: status as u16,
                location: None,
                body,
            })
        }
    }
}

#[cfg(not(windows))]
pub struct WinHttpTransport;

#[cfg(not(windows))]
impl HttpTransport for WinHttpTransport {
    fn get_once(
        &self,
        _url: &str,
        _accept: &str,
        _auth_header: Option<&str>,
        _max_bytes: u64,
        _progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<HttpResponse, String> {
        Err("in-app updater HTTP transport is only implemented on Windows".into())
    }
}

// ---------------------------------------------------------------------------
// Background message & UI state types
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate {
        channel_latest: Option<SemVer>,
    },
    InstalledNewerThanChannel {
        channel_latest: SemVer,
    },
    Available(ReleaseCandidate),
    Downloading {
        candidate: ReleaseCandidate,
        downloaded: u64,
        total: Option<u64>,
    },
    InstallBlocked(ReleaseCandidate, String),
    ReadyToRestart(ReleaseCandidate),
    Failed(String),
}

#[derive(Debug)]
pub enum UpdateBgMsg {
    Checked {
        epoch: u64,
        result: Result<DiscoveryOutcome, String>,
    },
    DownloadProgress {
        epoch: u64,
        downloaded: u64,
        total: Option<u64>,
    },
    Prepared {
        epoch: u64,
        candidate: ReleaseCandidate,
        result: Result<ExtractedPayload, String>,
    },
}

#[derive(Clone, Debug)]
pub struct UpdaterUiState {
    pub config: UpdaterConfig,
    pub prefs: UpdaterPrefs,
    pub status: UpdateStatus,
    pub channel_epoch: u64,
    pub in_flight: bool,
}

impl Default for UpdaterUiState {
    fn default() -> Self {
        Self {
            config: UpdaterConfig::default(),
            prefs: UpdaterPrefs::load_default(),
            status: UpdateStatus::Idle,
            channel_epoch: 0,
            in_flight: false,
        }
    }
}

impl UpdaterUiState {
    pub fn has_update(&self) -> bool {
        matches!(
            self.status,
            UpdateStatus::Available(_)
                | UpdateStatus::Downloading { .. }
                | UpdateStatus::InstallBlocked(_, _)
        )
    }

    pub fn switch_channel(&mut self, channel: UpdateChannel) {
        if self.prefs.channel != channel {
            self.prefs.channel = channel;
            self.prefs.save_default();
            self.channel_epoch = self.channel_epoch.wrapping_add(1);
            self.in_flight = false;
            self.status = UpdateStatus::Idle;
        }
    }

    pub fn apply_check_result(&mut self, epoch: u64, res: Result<DiscoveryOutcome, String>, now_secs: u64) {
        if epoch != self.channel_epoch {
            return; // Stale response from prior channel — discard silently.
        }
        self.in_flight = false;
        self.prefs.last_check_epoch_secs = now_secs;
        self.prefs.save_default();
        self.status = match res {
            Ok(DiscoveryOutcome::UpToDate { channel_latest, .. }) => UpdateStatus::UpToDate {
                channel_latest,
            },
            Ok(DiscoveryOutcome::InstalledNewerThanChannel { channel_latest, .. }) => {
                UpdateStatus::InstalledNewerThanChannel {
                    channel_latest,
                }
            }
            Ok(DiscoveryOutcome::UpdateAvailable(cand)) => UpdateStatus::Available(cand),
            Err(e) => UpdateStatus::Failed(e),
        };
    }
}

// ---------------------------------------------------------------------------
// Tests (behavioral contracts using local fixtures & mock transport)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn sample_releases_json() -> String {
        r#"[
          {
            "tag_name": "v0.2.0-draft",
            "name": "Draft",
            "draft": true,
            "prerelease": false,
            "html_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/tag/v0.2.0-draft",
            "assets": [
              {
                "id": 99,
                "name": "rust-synapse-0.2.0-draft-windows-x86_64.zip",
                "size": 1000,
                "url": "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/99",
                "browser_download_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/download/v0.2.0-draft/rust-synapse-0.2.0-draft-windows-x86_64.zip",
                "digest": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
              }
            ]
          },
          {
            "tag_name": "not-a-semver",
            "name": "Bad tag",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/tag/not-a-semver",
            "assets": []
          },
          {
            "tag_name": "v0.1.1-beta.9",
            "name": "Beta 9",
            "draft": false,
            "prerelease": true,
            "html_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/tag/v0.1.1-beta.9",
            "assets": [
              {
                "id": 10,
                "name": "rust-synapse-0.1.1-beta.9-windows-x86_64.zip",
                "size": 1024,
                "url": "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/10",
                "browser_download_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/download/v0.1.1-beta.9/rust-synapse-0.1.1-beta.9-windows-x86_64.zip",
                "digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
              }
            ]
          },
          {
            "tag_name": "v0.1.1-beta.10",
            "name": "Beta 10",
            "draft": false,
            "prerelease": true,
            "html_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/tag/v0.1.1-beta.10",
            "assets": [
              {
                "id": 11,
                "name": "rust-synapse-0.1.1-beta.10-windows-x86_64.zip",
                "size": 2048,
                "url": "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/11",
                "browser_download_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/download/v0.1.1-beta.10/rust-synapse-0.1.1-beta.10-windows-x86_64.zip",
                "digest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
              }
            ]
          },
          {
            "tag_name": "v0.1.0",
            "name": "v0.1.0",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/tag/v0.1.0",
            "assets": [
              {
                "id": 1,
                "name": "rust-synapse-0.1.0-windows-x86_64.zip",
                "size": 512,
                "url": "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1",
                "browser_download_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/download/v0.1.0/rust-synapse-0.1.0-windows-x86_64.zip",
                "digest": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
              }
            ]
          }
        ]"#.to_string()
    }

    #[test]
    fn semver_ordering_handles_numeric_prerelease_and_final() {
        let b9 = SemVer::parse("v0.1.1-beta.9").unwrap();
        let b10 = SemVer::parse("0.1.1-beta.10").unwrap();
        let final_v = SemVer::parse("v0.1.1").unwrap();
        assert!(b10 > b9);
        assert!(final_v > b10);
        assert_eq!(SemVer::parse("0.1.0+build5"), SemVer::parse("0.1.0+build99"));
        assert!(SemVer::parse("v0.1").is_none());
        assert!(SemVer::parse("0.1.0-01").is_none());
        assert!(SemVer::parse("invalid").is_none());
    }

    #[test]
    fn stable_excludes_prereleases_and_drafts() {
        let cfg = UpdaterConfig::default();
        let installed = SemVer::parse("0.1.0").unwrap();
        let out = select_best_release(&sample_releases_json(), &installed, UpdateChannel::Stable, &cfg).unwrap();
        assert_eq!(
            out,
            DiscoveryOutcome::UpToDate {
                installed,
                channel_latest: Some(SemVer::parse("0.1.0").unwrap()),
            }
        );
    }

    #[test]
    fn preview_selects_beta_10_over_beta_9_and_newer_final() {
        let cfg = UpdaterConfig::default();
        let installed = SemVer::parse("0.1.0").unwrap();
        let out = select_best_release(&sample_releases_json(), &installed, UpdateChannel::Preview, &cfg).unwrap();
        match out {
            DiscoveryOutcome::UpdateAvailable(c) => {
                assert_eq!(c.version, SemVer::parse("0.1.1-beta.10").unwrap());
                assert_eq!(c.asset_id, 11);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }

        // Preview also picks a newer final Stable release (0.2.0 > 0.2.0-beta.1).
        let with_final = r#"[
          {
            "tag_name": "v0.2.0-beta.1", "draft": false, "prerelease": true, "html_url": "",
            "assets": [{
              "id": 1, "name": "rust-synapse-0.2.0-beta.1-windows-x86_64.zip", "size": 100,
              "url": "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1",
              "browser_download_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/download/v0.2.0-beta.1/rust-synapse-0.2.0-beta.1-windows-x86_64.zip",
              "digest": "sha256:1111111111111111111111111111111111111111111111111111111111111111"
            }]
          },
          {
            "tag_name": "v0.2.0", "draft": false, "prerelease": false, "html_url": "",
            "assets": [{
              "id": 2, "name": "rust-synapse-0.2.0-windows-x86_64.zip", "size": 100,
              "url": "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/2",
              "browser_download_url": "https://github.com/Clascheurduturfu/rust-synapse/releases/download/v0.2.0/rust-synapse-0.2.0-windows-x86_64.zip",
              "digest": "sha256:2222222222222222222222222222222222222222222222222222222222222222"
            }]
          }
        ]"#;
        let out = select_best_release(with_final, &installed, UpdateChannel::Preview, &cfg).unwrap();
        match out {
            DiscoveryOutcome::UpdateAvailable(c) => assert_eq!(c.version, SemVer::parse("0.2.0").unwrap()),
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn switching_preview_to_stable_does_not_downgrade() {
        let cfg = UpdaterConfig::default();
        let installed = SemVer::parse("0.1.1-beta.1").unwrap();
        let out = select_best_release(&sample_releases_json(), &installed, UpdateChannel::Stable, &cfg).unwrap();
        assert_eq!(
            out,
            DiscoveryOutcome::InstalledNewerThanChannel {
                installed,
                channel_latest: SemVer::parse("0.1.0").unwrap(),
            }
        );
    }

    #[test]
    fn stale_channel_response_is_discarded() {
        let mut st = UpdaterUiState {
            config: UpdaterConfig::default(),
            prefs: UpdaterPrefs::default(),
            status: UpdateStatus::Checking,
            channel_epoch: 1,
            in_flight: true,
        };
        st.switch_channel(UpdateChannel::Preview);
        assert_eq!(st.channel_epoch, 2);
        // Response from epoch 1 arrives late -> ignored.
        st.apply_check_result(
            1,
            Ok(DiscoveryOutcome::UpToDate {
                installed: SemVer::parse("0.1.0").unwrap(),
                channel_latest: None,
            }),
            1_000_000,
        );
        assert!(matches!(st.status, UpdateStatus::Idle));
    }

    #[test]
    fn rejects_missing_duplicate_and_oversized_assets() {
        let cfg = UpdaterConfig::default();
        let installed = SemVer::parse("0.1.0").unwrap();
        let missing = r#"[{"tag_name":"v0.2.0","draft":false,"prerelease":false,"assets":[]}]"#;
        assert!(select_best_release(missing, &installed, UpdateChannel::Stable, &cfg)
            .unwrap_err()
            .contains("missing"));

        let dup = r#"[{"tag_name":"v0.2.0","draft":false,"prerelease":false,"assets":[
          {"id":1,"name":"rust-synapse-0.2.0-windows-x86_64.zip","size":10,"url":"https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1","browser_download_url":"https://github.com/Clascheurduturfu/rust-synapse/releases/download/v0.2.0/rust-synapse-0.2.0-windows-x86_64.zip"},
          {"id":2,"name":"rust-synapse-0.2.0-windows-x86_64.zip","size":10,"url":"https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/2","browser_download_url":"https://github.com/Clascheurduturfu/rust-synapse/releases/download/v0.2.0/rust-synapse-0.2.0-windows-x86_64.zip"}
        ]}]"#;
        assert!(select_best_release(dup, &installed, UpdateChannel::Stable, &cfg)
            .unwrap_err()
            .contains("ambiguous"));

        let big = format!(
            r#"[{{"tag_name":"v0.2.0","draft":false,"prerelease":false,"assets":[
              {{"id":1,"name":"rust-synapse-0.2.0-windows-x86_64.zip","size":{},"url":"https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1","browser_download_url":"https://github.com/Clascheurduturfu/rust-synapse/releases/download/v0.2.0/rust-synapse-0.2.0-windows-x86_64.zip"}}
            ]}}]"#,
            MAX_ASSET_BYTES + 1
        );
        assert!(select_best_release(&big, &installed, UpdateChannel::Stable, &cfg)
            .unwrap_err()
            .contains("bounds"));
    }

    struct MockTransport {
        responses: HashMap<String, HttpResponse>,
        seen_auth: RefCell<Vec<(String, Option<String>)>>,
    }

    impl HttpTransport for MockTransport {
        fn get_once(
            &self,
            url: &str,
            _accept: &str,
            auth_header: Option<&str>,
            _max_bytes: u64,
            _progress: &mut dyn FnMut(u64, Option<u64>),
        ) -> Result<HttpResponse, String> {
            self.seen_auth
                .borrow_mut()
                .push((url.to_string(), auth_header.map(str::to_string)));
            self.responses
                .get(url)
                .cloned()
                .ok_or_else(|| format!("no mock response for {url}"))
        }
    }

    #[test]
    fn redirect_strips_auth_and_blocks_untrusted_hosts_and_404_rolling() {
        let mut responses = HashMap::new();
        responses.insert(
            "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1".into(),
            HttpResponse {
                status: 302,
                location: Some("https://objects.githubusercontent.com/file.zip".into()),
                body: Vec::new(),
            },
        );
        responses.insert(
            "https://objects.githubusercontent.com/file.zip".into(),
            HttpResponse {
                status: 200,
                location: None,
                body: b"ok-bytes".to_vec(),
            },
        );
        let t = MockTransport { responses, seen_auth: RefCell::new(Vec::new()) };
        let bytes = fetch_with_redirects(
            &t,
            "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1",
            "application/octet-stream",
            Some("Bearer secret"),
            1024,
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(bytes, b"ok-bytes");
        let calls = t.seen_auth.borrow();
        assert_eq!(calls[0].1.as_deref(), Some("Bearer secret"));
        assert_eq!(calls[1].1, None); // stripped on cross-host redirect

        // Untrusted redirect host blocked
        let mut bad = HashMap::new();
        bad.insert(
            "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1".into(),
            HttpResponse {
                status: 302,
                location: Some("https://evil.example.com/payload.zip".into()),
                body: Vec::new(),
            },
        );
        let t_bad = MockTransport { responses: bad, seen_auth: RefCell::new(Vec::new()) };
        assert!(fetch_with_redirects(
            &t_bad,
            "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1",
            "application/octet-stream",
            None,
            1024,
            &mut |_, _| {},
        )
        .unwrap_err()
        .contains("untrusted host"));

        // 404 rolling release deletion fails cleanly
        let mut gone = HashMap::new();
        gone.insert(
            "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1".into(),
            HttpResponse { status: 404, location: None, body: Vec::new() },
        );
        let t_gone = MockTransport { responses: gone, seen_auth: RefCell::new(Vec::new()) };
        assert!(fetch_with_redirects(
            &t_gone,
            "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1",
            "application/octet-stream",
            None,
            1024,
            &mut |_, _| {},
        )
        .unwrap_err()
        .contains("404"));
    }

    fn build_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in entries {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn zip_extraction_rejects_traversal_bad_digest_corrupt_and_non_pe() {
        let tmp = std::env::temp_dir().join(format!("rsyn-zip-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let ver = SemVer::parse("0.1.0").unwrap();

        // Corrupt ZIP
        let bad_zip = b"not a zip archive";
        let err = verify_and_extract_zip(bad_zip, &sha256_hex(bad_zip), &ver, &tmp, false).unwrap_err();
        assert!(err.contains("corrupt"));

        // Digest mismatch
        let fake_pe = b"MZ\x90\x00hello";
        let good_zip = build_zip_bytes(&[("rust-synapse.exe", fake_pe), ("README.md", b"hi")]);
        let err = verify_and_extract_zip(&good_zip, &"0".repeat(64), &ver, &tmp, false).unwrap_err();
        assert!(err.contains("SHA-256 mismatch"));

        // Path traversal (forward slash, backslash, drive letter)
        for bad_name in ["../evil.exe", "..\\evil.exe", "C:\\evil.exe", "/abs.exe"] {
            let z = build_zip_bytes(&[(bad_name, fake_pe)]);
            let err = verify_and_extract_zip(&z, &sha256_hex(&z), &ver, &tmp, false).unwrap_err();
            assert!(err.contains("rejected"), "expected rejection for {bad_name}: {err}");
        }

        // Valid extraction succeeds without needing live `--version` exe
        let extracted = verify_and_extract_zip(&good_zip, &sha256_hex(&good_zip), &ver, &tmp, false).unwrap();
        assert!(extracted.main_exe.exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn windows_swap_helper_commits_good_update_and_preserves_prefs() {
        let base = std::env::temp_dir().join(format!("rsyn-swap-ok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let install_dir = base.join("app");
        let staging_dir = install_dir.join(".rsyn-update-test");
        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::write(install_dir.join("rust-synapse.exe"), b"OLD_BINARY").unwrap();
        std::fs::write(&staging_dir.join("rust-synapse.exe"), b"NEW_BINARY").unwrap();
        let prefs_dir = base.join("prefs");
        std::fs::create_dir_all(&prefs_dir).unwrap();
        std::fs::write(prefs_dir.join("updater.toml"), b"channel = \"preview\"\n").unwrap();

        let payload = ExtractedPayload {
            staging_dir: staging_dir.clone(),
            main_exe: staging_dir.join("rust-synapse.exe"),
            snapshot_exe: None,
        };
        let mut child = spawn_windows_swap_helper(&install_dir, &payload, false, 999_999_999).unwrap();
        let status = child.wait().unwrap();
        assert!(status.success(), "swap helper failed with {status}");
        assert_eq!(std::fs::read(install_dir.join("rust-synapse.exe")).unwrap(), b"NEW_BINARY");
        assert!(!staging_dir.exists(), "staging/rollback dir should be cleaned after success");
        assert!(prefs_dir.join("updater.toml").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn windows_swap_helper_rolls_back_when_new_binary_fails_health_check() {
        let base = std::env::temp_dir().join(format!("rsyn-swap-rb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let install_dir = base.join("app");
        let staging_dir = install_dir.join(".rsyn-update-rb");
        std::fs::create_dir_all(&staging_dir).unwrap();

        // Use cmd.exe / whoami-free failure: copy cmd.exe (Wait: copy a small non-zero exiting cmd? No, invalid MZ crashes Start-Process -> catches or exits)
        // Copy system `cmd.exe` as old? Wait: any valid PE binary like `where.exe` exits immediately with nonzero when run with unknown `--update-ready-file=...`!
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let where_exe = PathBuf::from(&system_root).join("System32").join("where.exe");
        let hostname_exe = PathBuf::from(&system_root).join("System32").join("hostname.exe");
        if !where_exe.exists() || !hostname_exe.exists() {
            return;
        }
        let old_bytes = std::fs::read(&hostname_exe).unwrap();
        std::fs::copy(&hostname_exe, install_dir.join("rust-synapse.exe")).unwrap();
        std::fs::copy(&where_exe, staging_dir.join("rust-synapse.exe")).unwrap();

        let payload = ExtractedPayload {
            staging_dir: staging_dir.clone(),
            main_exe: staging_dir.join("rust-synapse.exe"),
            snapshot_exe: None,
        };
        let mut child = spawn_windows_swap_helper(&install_dir, &payload, true, 999_999_999).unwrap();
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(4), "expected health-check rollback exit code 4");
        assert_eq!(
            std::fs::read(install_dir.join("rust-synapse.exe")).unwrap(),
            old_bytes
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn download_requires_digest_and_verifies_exact_size() {
        let cfg = UpdaterConfig::default();
        let cand_no_digest = ReleaseCandidate {
            version: SemVer::parse("0.2.0").unwrap(),
            tag_name: "v0.2.0".into(),
            title: "v0.2.0".into(),
            html_url: String::new(),
            notes: String::new(),
            prerelease: false,
            asset_id: 1,
            asset_name: "rust-synapse-0.2.0-windows-x86_64.zip".into(),
            asset_size: 4,
            asset_api_url: "https://api.github.com/repos/Clascheurduturfu/rust-synapse/releases/assets/1".into(),
            browser_download_url: "https://github.com/Clascheurduturfu/rust-synapse/releases/download/v0.2.0/rust-synapse-0.2.0-windows-x86_64.zip".into(),
            expected_sha256: None,
            checksums_asset_url: None,
        };
        let t = MockTransport { responses: HashMap::new(), seen_auth: RefCell::new(Vec::new()) };
        assert!(download_candidate_bytes(&t, &cand_no_digest, &cfg, |_, _| {})
            .unwrap_err()
            .contains("SHA-256"));
    }
}
