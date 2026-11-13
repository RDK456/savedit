//! Built-in delta updater for the app's UI content.
//!
//! The UI (HTML/JS/CSS) is bundled in the exe. A release publishes a signed manifest
//! (path -> sha256) plus content-addressed blobs. An update downloads only the files whose
//! hash changed, reuses every unchanged file locally, verifies each hash and the ed25519
//! signature, then switches `<app data>/content/active`. Assets are served from the active
//! version when it is newer than the bundled one, so a shell update with newer bundled
//! content always wins. Native shell updates go through tauri-plugin-updater (`shell_update`).
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::utils::assets::{AssetKey, AssetsIter, CspHash};
use tauri::{App, AppHandle, Assets, Emitter, Manager, Wry};

const PUBKEY: &str = include_str!("../keys/content.pub");
const UPDATE_URL: Option<&str> = option_env!("SAVEDIT_UPDATE_URL");

static DIR: OnceLock<PathBuf> = OnceLock::new();
static SHELL: OnceLock<semver::Version> = OnceLock::new();
static BUNDLED: OnceLock<Manifest> = OnceLock::new();
static ACTIVE: RwLock<Option<PathBuf>> = RwLock::new(None);

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct FileEntry { pub sha256: String, pub size: u64 }

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Manifest { pub version: String, pub min_shell: String, pub files: BTreeMap<String, FileEntry> }

fn ver(s: &str) -> semver::Version { semver::Version::parse(s).unwrap_or(semver::Version::new(0, 0, 0)) }
fn sha_hex(b: &[u8]) -> String { Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect() }

/// Relative asset path, refusing anything that could escape the content directory.
fn safe_rel(p: &str) -> Option<&str> {
    let p = p.trim_start_matches('/');
    let ok = !p.is_empty() && !p.contains('\\') && !p.contains(':') && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..");
    ok.then_some(p)
}

fn compute_active() -> Option<PathBuf> {
    let dir = DIR.get()?;
    let v = fs::read_to_string(dir.join("active")).ok()?;
    let d = dir.join(safe_rel(v.trim())?);
    let m: Manifest = serde_json::from_slice(&fs::read(d.join("manifest.json")).ok()?).ok()?;
    let newer = BUNDLED.get().map_or(true, |b| ver(&m.version) > ver(&b.version));
    (newer && ver(&m.min_shell) <= *SHELL.get()?).then_some(d)
}

fn active() -> Option<PathBuf> { ACTIVE.read().ok()?.clone() }

/// The manifest of what the app is showing right now, and where its files live (None = bundled).
fn current() -> Result<(Manifest, Option<PathBuf>), String> {
    if let Some(d) = active() {
        let m = serde_json::from_slice(&fs::read(d.join("manifest.json")).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        return Ok((m, Some(d)));
    }
    Ok((BUNDLED.get().cloned().ok_or("bundled manifest missing; build with `npm run build`")?, None))
}

pub struct Empty;
impl Assets<Wry> for Empty {
    fn get(&self, _: &AssetKey) -> Option<Cow<'_, [u8]>> { None }
    fn iter(&self) -> Box<AssetsIter<'_>> { Box::new(std::iter::empty()) }
    fn csp_hashes(&self, _: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> { Box::new(std::iter::empty()) }
}

/// Serves the active updated content first, then the assets embedded in the exe.
pub struct ContentAssets(pub Box<dyn Assets<Wry>>);
impl Assets<Wry> for ContentAssets {
    fn setup(&self, app: &App<Wry>) {
        self.0.setup(app);
        if let Ok(d) = app.path().app_local_data_dir() { let _ = DIR.set(d.join("content")); }
        let _ = SHELL.set(app.package_info().version.to_string().parse().unwrap_or(semver::Version::new(0, 0, 0)));
        if let Some(m) = self.0.get(&"manifest.json".into()).and_then(|b| serde_json::from_slice(&b).ok()) { let _ = BUNDLED.set(m); }
        if let Ok(mut a) = ACTIVE.write() { *a = compute_active(); }
    }
    fn get(&self, key: &AssetKey) -> Option<Cow<'_, [u8]>> {
        if let (Some(dir), Some(rel)) = (active(), safe_rel(key.as_ref())) {
            if let Ok(b) = fs::read(dir.join(rel)) { return Some(Cow::Owned(b)); }
        }
        self.0.get(key)
    }
    fn iter(&self) -> Box<AssetsIter<'_>> { self.0.iter() }
    fn csp_hashes(&self, p: &AssetKey) -> Box<dyn Iterator<Item = CspHash<'_>> + '_> { self.0.csp_hashes(p) }
}

fn base() -> Result<&'static str, String> {
    UPDATE_URL.map(|u| u.trim_end_matches('/')).filter(|u| !u.is_empty()).ok_or_else(|| "updates are not configured in this build".into())
}

async fn get(url: &str) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
    let r = client.get(url).send().await.map_err(|e| format!("Update server unreachable: {e}"))?;
    let r = r.error_for_status().map_err(|e| format!("Update server error: {e}"))?;
    Ok(r.bytes().await.map_err(|e| e.to_string())?.to_vec())
}

fn verify(body: &[u8], sig_b64: &[u8]) -> Result<(), String> {
    let pk: [u8; 32] = B64.decode(PUBKEY.trim()).ok().and_then(|k| k.try_into().ok()).ok_or("bad embedded update key")?;
    let sig = B64.decode(String::from_utf8_lossy(sig_b64).trim()).map_err(|_| "bad update signature")?;
    let sig = Signature::from_slice(&sig).map_err(|_| "bad update signature")?;
    VerifyingKey::from_bytes(&pk).map_err(|e| e.to_string())?
        .verify(body, &sig).map_err(|_| "update signature does not match; refusing to install".into())
}

async fn remote_manifest() -> Result<Manifest, String> {
    let b = base()?;
    let body = get(&format!("{b}/content/manifest.json")).await?;
    verify(&body, &get(&format!("{b}/content/manifest.sig")).await?)?;
    let m: Manifest = serde_json::from_slice(&body).map_err(|e| format!("bad update manifest: {e}"))?;
    if m.files.keys().any(|k| safe_rel(k).is_none()) || m.files.values().any(|f| f.sha256.len() != 64 || !f.sha256.bytes().all(|c| c.is_ascii_hexdigit())) {
        return Err("update manifest has invalid entries".into());
    }
    Ok(m)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    configured: bool, current: String, latest: Option<String>, available: bool,
    changed_files: usize, total_files: usize, download_bytes: u64, needs_shell: bool,
}

fn plan<'a>(cur: &Manifest, next: &'a Manifest) -> Vec<(&'a String, &'a FileEntry)> {
    next.files.iter().filter(|(k, f)| cur.files.get(*k) != Some(f)).collect()
}

#[tauri::command]
pub async fn update_check() -> Result<UpdateInfo, String> {
    let (cur, _) = current()?;
    let mut info = UpdateInfo {
        configured: base().is_ok(), current: cur.version.clone(), latest: None, available: false,
        changed_files: 0, total_files: 0, download_bytes: 0, needs_shell: false,
    };
    if !info.configured { return Ok(info); }
    let next = remote_manifest().await?;
    info.latest = Some(next.version.clone());
    info.available = ver(&next.version) > ver(&cur.version);
    info.needs_shell = info.available && ver(&next.min_shell) > *SHELL.get().ok_or("not ready")?;
    let changed = plan(&cur, &next);
    info.changed_files = changed.len();
    info.total_files = next.files.len();
    info.download_bytes = changed.iter().map(|(_, f)| f.size).sum();
    Ok(info)
}

/// Downloads only changed files, rebuilds the full version folder locally, then activates it.
#[tauri::command]
pub async fn update_apply(app: AppHandle) -> Result<String, String> {
    let next = remote_manifest().await?;
    let (cur, cur_dir) = current()?;
    if ver(&next.version) <= ver(&cur.version) { return Err("already up to date".into()); }
    if ver(&next.min_shell) > *SHELL.get().ok_or("not ready")? { return Err("this update needs the full app update".into()); }
    let dir = DIR.get().ok_or("no app data folder")?;
    let name = safe_rel(&next.version).ok_or("bad version")?;
    let staging = dir.join(format!("{name}.part"));
    let _ = fs::remove_dir_all(&staging);
    let changed = plan(&cur, &next);
    let (total, b) = (changed.len(), base()?);
    let mut done = 0;
    for (rel, f) in &next.files {
        // Tauri rewrites embedded HTML at build time (CSP), so a local copy that no longer matches is downloaded instead.
        let local = (cur.files.get(rel) == Some(f)).then(|| {
            cur_dir.as_ref().and_then(|d| fs::read(d.join(rel.as_str())).ok())
                .or_else(|| app.asset_resolver().get(rel.to_string()).map(|a| a.bytes))
        }).flatten().filter(|b| sha_hex(b) == f.sha256);
        let bytes = if let Some(b) = local { b } else {
            let data = get(&format!("{b}/content/files/{}", f.sha256)).await?;
            done += 1;
            let _ = app.emit("update-progress", (done, total.max(done)));
            data
        };
        if sha_hex(&bytes) != f.sha256 { return Err(format!("{rel} failed its integrity check; update cancelled")); }
        let out = staging.join(rel.as_str());
        fs::create_dir_all(out.parent().unwrap_or(&staging)).map_err(|e| e.to_string())?;
        fs::write(&out, bytes).map_err(|e| e.to_string())?;
    }
    fs::write(staging.join("manifest.json"), serde_json::to_vec(&next).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let target = dir.join(name);
    let _ = fs::remove_dir_all(&target);
    fs::rename(&staging, &target).map_err(|e| e.to_string())?;
    fs::write(dir.join("active.tmp"), name).map_err(|e| e.to_string())?;
    fs::rename(dir.join("active.tmp"), dir.join("active")).map_err(|e| e.to_string())?;
    *ACTIVE.write().map_err(|_| "lock poisoned")? = compute_active();
    prune(dir, &[Some(target.as_path()), cur_dir.as_deref()]);
    Ok(next.version)
}

/// Keep only the new version and the one it replaced.
fn prune(dir: &Path, keep: &[Option<&Path>]) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() && !keep.iter().flatten().any(|k| *k == p) { let _ = fs::remove_dir_all(p); }
    }
}

/// Full native update (only when a content update requires a newer shell).
#[tauri::command]
pub async fn shell_update(app: AppHandle) -> Result<bool, String> {
    use tauri_plugin_updater::UpdaterExt;
    let url = format!("{}/shell/latest.json", base()?).parse().map_err(|e| format!("{e}"))?;
    let up = app.updater_builder().endpoints(vec![url]).map_err(|e| e.to_string())?.build().map_err(|e| e.to_string())?;
    let Some(update) = up.check().await.map_err(|e| e.to_string())? else { return Ok(false) };
    update.download_and_install(|_, _| {}, || {}).await.map_err(|e| e.to_string())?;
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_escaping_paths() {
        for bad in ["../x", "a/../b", "C:/x", "a\\b", "", "a//b", "./a"] { assert!(safe_rel(bad).is_none(), "{bad}"); }
        assert_eq!(safe_rel("/js/app.js"), Some("js/app.js"));
    }
    #[test]
    fn plans_only_changed_files() {
        let f = |s: &str| FileEntry { sha256: s.repeat(64), size: 10 };
        let a = Manifest { version: "1.0.0".into(), min_shell: "1.0.0".into(), files: [("a".into(), f("1")), ("b".into(), f("2"))].into() };
        let b = Manifest { version: "1.0.1".into(), min_shell: "1.0.0".into(), files: [("a".into(), f("1")), ("b".into(), f("3")), ("c".into(), f("4"))].into() };
        let p: Vec<_> = plan(&a, &b).into_iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(p, ["b", "c"]);
    }
}
