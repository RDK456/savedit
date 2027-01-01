#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod content;
mod live;
mod live_os;
mod saves;
mod hotkeys;

use std::path::{Path, PathBuf};
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
fn read_file(path: String) -> Result<Response, String> {
    std::fs::read(&path).map(Response::new).map_err(|e| format!("Could not read {path}: {e}"))
}

/// Last change time in ms, to notice when the game rewrites an open save.
#[tauri::command]
fn file_mtime(path: String) -> Option<u64> {
    std::fs::metadata(path).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64)
}

/// Earlier versions of a save live in app data, one folder per save path (FNV-1a of the path, stable across builds).
fn history_dir(app: &AppHandle, path: &Path) -> Option<PathBuf> {
    let key = path.display().to_string().to_lowercase();
    let h = key.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    Some(app.path().app_local_data_dir().ok()?.join("history").join(format!("{h:016x}")))
}
const KEEP_VERSIONS: usize = 20;
fn keep_version(app: &AppHandle, path: &Path, name: &str) {
    let Some(dir) = history_dir(app, path) else { return };
    if std::fs::create_dir_all(&dir).is_err() { return; }
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let _ = std::fs::copy(path, dir.join(format!("{ms}-{name}")));
    let mut old = versions(&dir);
    while old.len() > KEEP_VERSIONS { if let Some((p, ..)) = old.pop() { let _ = std::fs::remove_file(p); } }
}
/// (path, ms, size), newest first
fn versions(dir: &Path) -> Vec<(String, u64, u64)> {
    let mut v: Vec<(String, u64, u64)> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        let ms: u64 = n.split_once('-')?.0.parse().ok()?;
        Some((e.path().display().to_string(), ms, e.metadata().ok()?.len()))
    }).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    v
}
#[tauri::command]
fn file_versions(app: AppHandle, path: String) -> Vec<(String, u64, u64)> {
    history_dir(&app, Path::new(&path)).map(|d| versions(&d)).unwrap_or_default()
}

/// Our last written copy, when the file on disk went back to a version we had replaced
/// (Steam Cloud, or the game saving its old state).
#[tauri::command]
fn file_reverted(app: AppHandle, path: String) -> Option<String> {
    let dir = history_dir(&app, Path::new(&path))?;
    went_back(&dir, &std::fs::read(&path).ok()?)
}
const MINE: &str = "mine.bin"; // no "-" in the name, so versions() leaves it out
fn went_back(dir: &Path, now: &[u8]) -> Option<String> {
    let mine = dir.join(MINE);
    if std::fs::read(&mine).ok()? == now { return None; }
    versions(dir).iter().any(|(p, _, size)| *size == now.len() as u64 && std::fs::read(p).is_ok_and(|b| b == now)).then(|| mine.display().to_string())
}

/// Saves atomically. The first save keeps the untouched original next to it as `<name>.bak`;
/// every save also keeps the version it replaces in app data (the last 20).
#[tauri::command]
fn write_file(app: AppHandle, request: Request<'_>) -> Result<Option<String>, String> {
    let raw = request.headers().get("x-path").and_then(|v| v.to_str().ok()).ok_or("missing file path")?;
    let path = PathBuf::from(percent_decode(raw)?);
    let InvokeBody::Raw(bytes) = request.body() else { return Err("expected file bytes".into()) };
    let name = path.file_name().ok_or("invalid file path")?.to_string_lossy().to_string();
    let bak = path.with_file_name(format!("{name}.bak"));
    if path.exists() && !bak.exists() {
        std::fs::copy(&path, &bak).map_err(|e| format!("Could not create the backup {}: {e}", bak.display()))?;
    }
    let replaced = path.exists();
    if replaced { keep_version(&app, &path, &name); }
    let tmp = path.with_file_name(format!("{name}.savedit-tmp"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Could not replace {}: {e}. Is the game still running?", path.display())
    })?;
    if let Some(d) = history_dir(&app, &path).filter(|_| replaced) { let _ = std::fs::write(d.join(MINE), bytes); }
    Ok(bak.exists().then(|| bak.display().to_string()))
}

#[tauri::command]
async fn open_dialog(app: AppHandle) -> Option<String> {
    app.dialog().file().set_title("Open a save file").blocking_pick_file()
        .and_then(|f| f.into_path().ok()).map(|p| p.display().to_string())
}

#[tauri::command]
async fn save_dialog(app: AppHandle, current: String) -> Option<String> {
    let p = Path::new(&current);
    let mut d = app.dialog().file().set_title("Save a copy as");
    if let Some(dir) = p.parent().filter(|d| !d.as_os_str().is_empty()) { d = d.set_directory(dir); }
    if let Some(n) = p.file_name() { d = d.set_file_name(n.to_string_lossy()); }
    d.blocking_save_file().and_then(|f| f.into_path().ok()).map(|p| p.display().to_string())
}

/// A save passed on the command line ("Open with" / drag onto the .exe).
#[tauri::command]
fn startup_file() -> Option<String> {
    std::env::args().skip(1).find(|a| !a.starts_with('-') && Path::new(a).is_file())
}

fn percent_decode(s: &str) -> Result<String, String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()).ok_or("bad path encoding")?;
            out.push(h);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "bad path encoding".into())
}

fn main() {
    let mut ctx = tauri::generate_context!();
    let embedded = ctx.set_assets(Box::new(content::Empty));
    ctx.set_assets(Box::new(content::ContentAssets(embedded)));
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            read_file, file_mtime, file_versions, file_reverted, write_file, open_dialog, save_dialog, startup_file, saves::find_saves, saves::save_info, hotkeys::live_hotkeys, hotkeys::live_compact,
            content::update_check, content::update_apply, content::shell_update,
            live::live_processes, live::live_attach, live::live_detach, live::live_scan, live::live_read, live::live_write, live::live_freeze, live::live_range, live::live_keep, live::live_pid, live::live_progress, live::live_cancel, live::live_elevate, live::live_values, live::live_by_name, live::live_locate, live::live_signature, live::live_resolve, live::live_paths, live::live_paths_still
        ])
        .run(ctx)
        .expect("error while running Save Editor");
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_paths() {
        assert_eq!(super::percent_decode("C%3A%5Csaves%5CH%C3%A9ro%20.sav").unwrap(), "C:\\saves\\Héro .sav");
        assert!(super::percent_decode("%zz").is_err());
    }
}

#[cfg(test)]
mod history_tests {
    #[test]
    fn versions_newest_first_and_skips_others() {
        let d = std::env::temp_dir().join(format!("savedit-v-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for n in ["100-a.sav", "300-a.sav", "200-a.sav", "notes.txt"] { std::fs::write(d.join(n), b"x").unwrap(); }
        let v = super::versions(&d);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(v.iter().map(|x| x.1).collect::<Vec<_>>(), [300, 200, 100]);
    }
    #[test]
    fn notices_an_old_version_coming_back() {
        let d = std::env::temp_dir().join(format!("savedit-r-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("100-a.sav"), b"old").unwrap();
        std::fs::write(d.join(super::MINE), b"new").unwrap();
        let r = [b"old", b"new", b"xyz"].map(|b| super::went_back(&d, b).is_some());
        let n = super::versions(&d).len();
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!((r, n), ([true, false, false], 1)); // put back, ours, the game's own newer save
    }
}
