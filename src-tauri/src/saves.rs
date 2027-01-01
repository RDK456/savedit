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
const NOISE: [&str; 9] = ["cache", "addressables", "assetbundle", "sentry", "crash", "metrics", "analytics", "graphic", "log"];
fn noise(n: &str) -> bool { NOISE.iter().any(|w| n.contains(w)) }

fn is_save(p: &Path) -> bool {
    let n = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    // RPG Maker keeps its options and slot list in files that look like saves
    !noise(&n) && !n.starts_with("config.r") && !n.starts_with("global.r") && (n == "persistent" || p.extension().is_some_and(|e| EXT.contains(&e.to_string_lossy().to_ascii_lowercase().as_str())))
}

/// Save-like files under `dir`, at most `depth` folders down. `game` names whatever is found.
fn walk(dir: &Path, depth: u32, game: &str, out: &mut Vec<SaveFile>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if out.len() >= 100 { return; } // per game, so one game cannot crowd out the rest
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
        if dir.is_dir() { add(&dir, depth, &n, out); }
    }
}
fn add(dir: &Path, depth: u32, game: &str, out: &mut Vec<SaveFile>) {
    let mut v = vec![];
    walk(dir, depth, game, &mut v);
    out.append(&mut v);
}

/// Saves kept beside the game itself: RPG Maker (www\save, save, or the game folder), Ren'Py, and many small games.
fn game_folders(root: &Path, out: &mut Vec<SaveFile>) {
    for g in std::fs::read_dir(root).into_iter().flatten().flatten().filter(|e| e.path().is_dir()) {
        let (dir, name) = (g.path(), g.file_name().to_string_lossy().to_string());
        for sub in ["www/save", "save", "saves", "savedata", "game/saves"] {
            let d = dir.join(sub);
            if d.is_dir() { add(&d, 2, &name, out); }
        }
        let mut top = vec![];
        walk(&dir, 0, &name, &mut top);
        out.extend(top.into_iter().filter(|s| [".rxdata", ".rvdata", ".rvdata2"].iter().any(|e| s.path.to_ascii_lowercase().ends_with(e))));
    }
}

/// The value of `"key"  "value"` lines in Steam's text files (libraryfolders.vdf, appmanifest_*.acf).
fn vdf<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = String> + 'a {
    text.lines().filter_map(move |l| {
        let mut q = l.trim().split('"').skip(1).step_by(2);
        (q.next()?.eq_ignore_ascii_case(key)).then(|| q.next().map(|v| v.replace("\\\\", "\\")))?
    })
}
/// Steam's own folder, then every library folder on any drive.
fn steam() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut homes: Vec<PathBuf> = crate::live_os::steam_path().map(PathBuf::from).into_iter().collect();
    homes.extend(["C:\\Program Files (x86)\\Steam", "C:\\Program Files\\Steam"].map(PathBuf::from));
    homes.retain(|h| h.is_dir());
    let mut libs = homes.clone();
    for h in &homes {
        if let Ok(t) = std::fs::read_to_string(h.join("steamapps").join("libraryfolders.vdf")) { libs.extend(vdf(&t, "path").map(PathBuf::from)); }
    }
    (unique(homes), unique(libs))
}
fn unique(v: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    v.into_iter().filter(|p| seen.insert(p.display().to_string().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string())).collect()
}
/// (name, folder) of an installed Steam game
fn steam_app(libs: &[PathBuf], id: &str) -> Option<(String, String)> {
    libs.iter().find_map(|l| {
        let t = std::fs::read_to_string(l.join("steamapps").join(format!("appmanifest_{id}.acf"))).ok()?;
        let r = (vdf(&t, "name").next()?, vdf(&t, "installdir").next()?);
        Some(r)
    })
}

/// The Steam app id of a save in Steam Cloud's folder: userdata\<user>\<app id>\remote
fn cloud_id(path: &str) -> Option<String> {
    let l = path.to_lowercase();
    let mut c = l[l.find("\\userdata\\")? + 10..].split('\\');
    let (_, id, remote) = (c.next()?, c.next()?, c.next()?);
    (remote == "remote" && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_string())
}
/// The game a save belongs to, from where it is kept.
fn game_of(path: &str) -> Option<String> {
    let l = path.to_ascii_lowercase(); // same length as `path`, so offsets fit both
    [("\\appdata\\locallow\\", 1), ("\\appdata\\roaming\\renpy\\", 0), ("\\appdata\\roaming\\godot\\app_userdata\\", 0), ("\\appdata\\roaming\\itch\\apps\\", 0),
     ("\\steamapps\\common\\", 0), ("\\gog games\\", 0), ("\\epic games\\", 0), ("\\saved games\\", 0), ("\\my games\\", 0), ("\\appdata\\local\\", 0)].iter().find_map(|(m, n)| {
        let c: Vec<&str> = path[l.find(m)? + m.len()..].split('\\').collect();
        (c.len() > n + 1).then(|| c[*n].to_string())
    })
}
fn norm(s: &str) -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() }
/// Is this program the game that owns the save? By its folder (the save sits beside it), or by the game's name.
fn owns(path: &str, names: &[String], exe: &str, title: &str) -> bool {
    let (p, e) = (path.to_lowercase(), exe.to_lowercase());
    let Some((dir, file)) = e.rsplit_once('\\') else { return false };
    if file == "explorer.exe" { return false; }
    // at most <game>\www\save\slot: a launcher further up is not the game
    if p.strip_prefix(dir).is_some_and(|r| r.starts_with('\\') && r.matches('\\').count() <= 4) { return true; }
    let stem = norm(file.trim_end_matches(".exe").trim_end_matches("-shipping").trim_end_matches("-win64").trim_end_matches("-win32").trim_end_matches("-wingdk"));
    names.iter().map(|n| norm(n.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches('-'))).filter(|k| k.chars().count() >= 3)
        .any(|k| stem == k || norm(title) == k || dir.split('\\').any(|d| norm(d) == k))
}

#[derive(Serialize, Default)]
pub struct SaveInfo { game: Option<String>, running: Option<String> }
/// Which game a save belongs to, and the name of that game's program if it is running now.
#[tauri::command]
pub async fn save_info(path: String) -> SaveInfo {
    tauri::async_runtime::spawn_blocking(move || {
        let app = cloud_id(&path).and_then(|id| steam_app(&steam().1, &id));
        let game = app.as_ref().map(|a| a.0.clone()).or_else(|| game_of(&path));
        let names: Vec<String> = game.iter().cloned().chain(app.map(|a| a.1)).collect();
        let wins = crate::live_os::windows(); // a game has a window; its crash reporter or service may not
        let running = wins.iter().filter(|(pid, _)| **pid != std::process::id())
            .find(|(pid, title)| crate::live_os::exe_path(**pid).is_some_and(|e| owns(&path, &names, &e, title))).map(|(_, t)| t.clone());
        SaveInfo { game, running }
    }).await.unwrap_or_default()
}

pub fn find(home: &Path, local: &Path, roaming: &Path, docs: &Path, beside: &[PathBuf]) -> Vec<SaveFile> {
    let mut out = vec![];
    games(&home.join("AppData").join("LocalLow"), 1, &[], 3, &mut out); // Unity
    games(local, 0, &["Saved", "SaveGames"], 2, &mut out);             // Unreal
    games(&roaming.join("RenPy"), 0, &[], 1, &mut out);                // Ren'Py
    games(&home.join("Saved Games"), 0, &[], 3, &mut out);
    games(&docs.join("My Games"), 0, &[], 3, &mut out);
    games(&roaming.join("Godot").join("app_userdata"), 0, &[], 2, &mut out); // Godot
    game_folders(&roaming.join("itch").join("apps"), &mut out);
    for r in beside { game_folders(r, &mut out); }
    out
}

#[tauri::command]
pub async fn find_saves() -> Vec<SaveFile> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from).unwrap_or_default();
    let home = env("USERPROFILE");
    tauri::async_runtime::spawn_blocking(move || {
        let (homes, libs) = steam();
        let mut beside: Vec<PathBuf> = libs.iter().map(|l| l.join("steamapps").join("common")).collect();
        beside.extend(["C:\\GOG Games", "C:\\Program Files (x86)\\GOG Galaxy\\Games", "C:\\Program Files\\Epic Games"].map(PathBuf::from));
        let mut out = find(&home, &env("LOCALAPPDATA"), &env("APPDATA"), &home.join("Documents"), &beside);
        let mut cloud = vec![];
        for h in homes { games(&h.join("userdata"), 1, &["remote"], 3, &mut cloud); } // Steam Cloud: <user>\<appid>\remote
        let mut names = std::collections::HashMap::new();
        for s in &mut cloud { // the folder is only an app id: show the game's name
            let n = names.entry(s.game.clone()).or_insert_with(|| steam_app(&libs, &s.game).map(|a| a.0)).clone();
            s.game = n.unwrap_or_else(|| format!("Steam app {}", s.game));
        }
        out.append(&mut cloud);
        out.sort_by(|a, b| b.modified.cmp(&a.modified));
        out.truncate(1000);
        out
    }).await.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_saves_in_the_usual_places() {
        let t = std::env::temp_dir().join(format!("savedit-saves-{}", std::process::id()));
        let mk = |p: &str, body: &[u8]| { let f = t.join(p); std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(f, body).unwrap(); };
        mk("home/AppData/LocalLow/Studio/Hero Game/slot1.es3", b"{}");
        mk("home/AppData/LocalLow/Studio/Hero Game/com.unity.addressables/1.json", b"{}"); // downloaded game data
        mk("home/AppData/LocalLow/Unity/Analytics/x.json", b"{}");      // tool folder: skipped
        mk("local/Racer/Saved/SaveGames/0.sav", b"GVAS");
        mk("local/Racer/Saved/Logs/log.json", b"{}");                    // not a save folder
        mk("roaming/RenPy/vn-123/persistent", b"x");
        mk("home/Saved Games/Sniper/profile.sav", b"x");
        mk("home/Saved Games/Sniper/readme.txt", b"x");                  // not a save type
        mk("home/Saved Games/Sniper/GraphicsSettings.json", b"x");       // settings, not progress
        mk("home/AppData/LocalLow/Studio/Hero Game/AssetBundles/c.es3", b"x"); // cache folder
        mk("roaming/Godot/app_userdata/Farm/save1.save", b"x");
        mk("lib/Quest/www/save/file1.rpgsave", b"x");
        mk("lib/Quest/www/save/config.rpgsave", b"x");                    // options, not progress
        mk("lib/Ace/Save01.rvdata2", b"x");
        mk("lib/Ace/settings.json", b"x");                                // the game's own file, not a save folder
        let r = super::find(&t.join("home"), &t.join("local"), &t.join("roaming"), &t.join("docs"), &[t.join("lib")]);
        let mut got: Vec<_> = r.iter().map(|s| (s.game.as_str(), s.path.rsplit(['\\', '/']).next().unwrap())).collect();
        got.sort();
        assert_eq!(got, [("Ace", "Save01.rvdata2"), ("Farm", "save1.save"), ("Hero Game", "slot1.es3"), ("Quest", "file1.rpgsave"), ("Racer", "0.sav"), ("Sniper", "profile.sav"), ("vn-123", "persistent")]);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn knows_the_game_and_whether_it_runs() {
        let g = |p: &str| super::game_of(p);
        assert_eq!(g("C:\\Users\\a\\AppData\\LocalLow\\Studio\\Hero Game\\s.es3").as_deref(), Some("Hero Game"));
        assert_eq!(g("D:\\SteamLibrary\\steamapps\\common\\Quest\\www\\save\\file1.rpgsave").as_deref(), Some("Quest"));
        assert_eq!(g("D:\\stuff\\a.sav"), None);
        assert_eq!(super::cloud_id("D:\\Steam\\userdata\\12\\620\\remote\\a.sav").as_deref(), Some("620"));
        let n = |s: &str| vec![s.to_string()];
        let quest = "D:\\SteamLibrary\\steamapps\\common\\Quest\\www\\save\\file1.rpgsave";
        assert!(super::owns(quest, &[], "D:\\SteamLibrary\\steamapps\\common\\Quest\\Game.exe", "x"));
        assert!(!super::owns("C:\\Steam\\steamapps\\common\\Quest\\www\\save\\f.rpgsave", &n("Quest"), "C:\\Steam\\steam.exe", "Steam"));
        let low = "C:\\Users\\a\\AppData\\LocalLow\\Studio\\Hero Game\\s.es3";
        assert!(super::owns(low, &n("Hero Game"), "E:\\x\\HeroGame.exe", ""));
        assert!(super::owns("C:\\x", &n("Racer"), "E:\\y\\Racer-Win64-Shipping.exe", ""));
        assert!(super::owns("C:\\x", &n("vn-1234"), "E:\\y\\VN2.exe", "VN") == false); // too short a name to trust
        assert!(!super::owns(low, &n("Hero Game"), "C:\\Windows\\explorer.exe", "Hero Game"));
        assert!(!super::owns(low, &n("Hero Game"), "C:\\b\\chrome.exe", "Hero Game wiki"));
    }
    #[test]
    fn reads_steam_text_files() {
        let t = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t}\n}";
        assert_eq!(super::vdf(t, "path").collect::<Vec<_>>(), ["D:\\SteamLibrary"]);
    }
}
