// Live game helpers for playing with the app in the background:
// global hotkeys Ctrl+Alt+1..9 (one per saved value) and a small always-on-top window.
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, LogicalSize, WebviewWindow};

/// Thread that owns the hotkeys (Windows ties them to the thread that registered them).
static THREAD: Mutex<u32> = Mutex::new(0);

/// Registers Ctrl+Alt+1..`count` (at most 9) and the same with Shift; each press emits "hotkey" with its id (Shift: 10 + number).
/// Returns the numbers that were free; another program may own some.
#[tauri::command]
pub fn live_hotkeys(app: AppHandle, count: u32) -> Result<Vec<u32>, String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, PostThreadMessageW, MSG, WM_HOTKEY, WM_QUIT};
        let mut t = THREAD.lock().map_err(|e| e.to_string())?;
        if *t != 0 { unsafe { PostThreadMessageW(*t, WM_QUIT, 0, 0) }; *t = 0; }
        if count == 0 { return Ok(vec![]); }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            // id i: Ctrl+Alt+i locks; id 10+i: Ctrl+Alt+Shift+i sets the value's hotkey value
            let reg = |id: u32, m, i: u32| RegisterHotKey(std::ptr::null_mut(), id as i32, m | MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x30 + i) != 0;
            let ok: Vec<u32> = (1..=count.min(9)).flat_map(|i| [(i, 0), (10 + i, MOD_SHIFT)]).filter(|&(id, m)| reg(id, m, id % 10)).map(|(id, _)| id).collect();
            let _ = tx.send((GetCurrentThreadId(), ok.clone()));
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                if msg.message == WM_HOTKEY { let _ = app.emit("hotkey", msg.wParam as u32); }
            }
            for i in ok { UnregisterHotKey(std::ptr::null_mut(), i as i32); }
        });
        let (id, ok) = rx.recv().map_err(|e| e.to_string())?;
        *t = id;
        Ok(ok)
    }
    #[cfg(not(windows))]
    { let _ = (app, count); Ok(vec![]) }
}

/// Small always-on-top window over the game, or back to the normal one.
#[tauri::command]
pub fn live_compact(window: WebviewWindow, on: bool) -> Result<(), String> {
    let e = |e: tauri::Error| e.to_string();
    if on {
        window.unmaximize().map_err(e)?;
        window.set_min_size(Some(LogicalSize::new(300.0, 220.0))).map_err(e)?;
        window.set_size(LogicalSize::new(380.0, 460.0)).map_err(e)?;
    } else {
        window.set_size(LogicalSize::new(1280.0, 820.0)).map_err(e)?;
        window.set_min_size(Some(LogicalSize::new(900.0, 600.0))).map_err(e)?;
        window.center().map_err(e)?;
    }
    window.set_always_on_top(on).map_err(e)
}
