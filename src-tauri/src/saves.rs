// Finds game saves in the usual places on Windows, newest first.
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Serialize, Debug)]
pub struct SaveFile { game: String, path: String, size: u64, modified: u64 }

const EXT: [&str; 14] = ["sav", "save", "es3", "dat", "json", "rpgsave", "rmmzsave", "rxdata", "rvdata", "rvdata2", "nson", "srm", "sl2", "data"];
// skips the folders of tools and launchers that sit next to games
const SKIP: [&str; 8] = ["microsoft", "nvidia", "unity", "google", "crashdumps", "logs", "cache", "temp"];
// folders and files that hold caches, crash reports and graphics settings, not progress
const NOISE: [&str; 8] = ["cache", "assetbundle", "sentry", "crash", "metrics", "analytics", "graphic", "log"];
fn noise(n: &str) -> bool { NOISE.iter().any(|w| n.contains(w)) }

fn is_save(p: &Path) -> bool {
    let n = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    !noise(&n) && (n == "persistent" || p.extension().is_some_and(|e| EXT.contains(&e.to_string_lossy().to_ascii_lowercase().as_str())))
}

/// Save-like files under `dir`, at most `depth` folders down. `game` names whatever is found.
fn walk(dir: &Path, depth: u32, game: &str, out: &mut Vec<SaveFile>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if out.len() >= 400 { return; }
        let p = e.path();
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            if depth > 0 && !SKIP.iter().any(|s| n == *s) && !noise(&n) { walk(&p, depth - 1, game, out); }
        } else if is_save(&p) && m.len() > 0 && m.len() < 256 << 20 {
            let modified = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            out.push(SaveFile { game: game.to_string(), path: p.display().to_string(), size: m.len(), modified });
        }
    }
}

/// Each folder in `root` is one game (`skip` levels down: LocalLow is Company\Game).
fn games(root: &Path, skip: u32, sub: &[&str], depth: u32, out: &mut Vec<SaveFile>) {
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for e in rd.flatten().filter(|e| e.path().is_dir()) {
        let n = e.file_name().to_string_lossy().to_string();
        if SKIP.contains(&n.to_ascii_lowercase().as_str()) { continue; }
        if skip > 0 { games(&e.path(), skip - 1, sub, depth, out); continue; }
        let dir = sub.iter().fold(e.path(), |d, s| d.join(s));
        if dir.is_dir() { walk(&dir, depth, &n, out); }
    }
}

pub fn find(home: &Path, local: &Path, roaming: &Path, docs: &Path) -> Vec<SaveFile> {
    let mut out = vec![];
    games(&home.join("AppData").join("LocalLow"), 1, &[], 3, &mut out); // Unity
    games(local, 0, &["Saved", "SaveGames"], 2, &mut out);             // Unreal
    games(&roaming.join("RenPy"), 0, &[], 1, &mut out);                // Ren'Py
    games(&home.join("Saved Games"), 0, &[], 3, &mut out);
    games(&docs.join("My Games"), 0, &[], 3, &mut out);
    for steam in ["C:\\Program Files (x86)\\Steam\\userdata", "C:\\Program Files\\Steam\\userdata"] {
        games(Path::new(steam), 1, &["remote"], 3, &mut out);           // Steam Cloud: <user>\<appid>\remote
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out.truncate(300);
    out
}

#[tauri::command]
pub async fn find_saves() -> Vec<SaveFile> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from).unwrap_or_default();
    let home = env("USERPROFILE");
    tauri::async_runtime::spawn_blocking(move || find(&home, &env("LOCALAPPDATA"), &env("APPDATA"), &home.join("Documents")))
        .await.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_saves_in_the_usual_places() {
        let t = std::env::temp_dir().join(format!("savedit-saves-{}", std::process::id()));
        let mk = |p: &str, body: &[u8]| { let f = t.join(p); std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(f, body).unwrap(); };
        mk("home/AppData/LocalLow/Studio/Hero Game/slot1.es3", b"{}");
        mk("home/AppData/LocalLow/Unity/Analytics/x.json", b"{}");      // tool folder: skipped
        mk("local/Racer/Saved/SaveGames/0.sav", b"GVAS");
        mk("local/Racer/Saved/Logs/log.json", b"{}");                    // not a save folder
        mk("roaming/RenPy/vn-123/persistent", b"x");
        mk("home/Saved Games/Sniper/profile.sav", b"x");
        mk("home/Saved Games/Sniper/readme.txt", b"x");                  // not a save type
        mk("home/Saved Games/Sniper/GraphicsSettings.json", b"x");       // settings, not progress
        mk("home/AppData/LocalLow/Studio/Hero Game/AssetBundles/c.es3", b"x"); // cache folder
        let r = super::find(&t.join("home"), &t.join("local"), &t.join("roaming"), &t.join("docs"));
        let mut got: Vec<_> = r.iter().map(|s| (s.game.as_str(), s.path.rsplit(['\\', '/']).next().unwrap())).collect();
        got.sort();
        assert_eq!(got, [("Hero Game", "slot1.es3"), ("Racer", "0.sav"), ("Sniper", "profile.sav"), ("vn-123", "persistent")]);
        let _ = std::fs::remove_dir_all(&t);
    }
}
