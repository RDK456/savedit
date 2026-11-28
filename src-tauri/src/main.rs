#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod content;
mod live;
mod live_os;
mod saves;
mod hotkeys;

use std::path::{Path, PathBuf};
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::AppHandle;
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

/// Saves atomically. The first save keeps the untouched original next to it as `<name>.bak`.
#[tauri::command]
fn write_file(request: Request<'_>) -> Result<Option<String>, String> {
    let raw = request.headers().get("x-path").and_then(|v| v.to_str().ok()).ok_or("missing file path")?;
    let path = PathBuf::from(percent_decode(raw)?);
    let InvokeBody::Raw(bytes) = request.body() else { return Err("expected file bytes".into()) };
    let name = path.file_name().ok_or("invalid file path")?.to_string_lossy().to_string();
    let bak = path.with_file_name(format!("{name}.bak"));
    if path.exists() && !bak.exists() {
        std::fs::copy(&path, &bak).map_err(|e| format!("Could not create the backup {}: {e}", bak.display()))?;
    }
    let tmp = path.with_file_name(format!("{name}.savedit-tmp"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Could not replace {}: {e}. Is the game still running?", path.display())
    })?;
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
            read_file, file_mtime, write_file, open_dialog, save_dialog, startup_file, saves::find_saves, hotkeys::live_hotkeys, hotkeys::live_compact,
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
