//! Windows calls for the live editor: processes, windows, icons, modules, memory.
//! User-mode only (Read/WriteProcessMemory, VirtualQueryEx); no injection, no drivers.
#![allow(clippy::missing_safety_doc)]

pub struct ProcRow { pub pid: u32, pub parent: u32, pub name: String }
pub struct Module { pub name: String, pub path: String, pub base: u64, pub size: u64 }

#[cfg(windows)]
mod imp {
    use super::*;
    use std::collections::HashMap;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    use windows_sys::Win32::System::Memory::*;
    use windows_sys::Win32::System::Threading::*;
    use windows_sys::Win32::UI::Shell::{ExtractIconExW, ShellExecuteW};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub struct Proc(HANDLE);
    unsafe impl Send for Proc {}
    unsafe impl Sync for Proc {}
    impl Drop for Proc { fn drop(&mut self) { unsafe { CloseHandle(self.0) }; } }

    fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }
    fn from_wide(w: &[u16]) -> String { String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())]) }

    pub fn processes() -> Vec<ProcRow> {
        let mut out = vec![];
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE { return out; }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e);
            while ok != 0 {
                out.push(ProcRow { pid: e.th32ProcessID, parent: e.th32ParentProcessID, name: from_wide(&e.szExeFile) });
                ok = Process32NextW(snap, &mut e);
            }
            CloseHandle(snap);
        }
        out
    }

    /// pid -> title of its main visible, unowned, titled window
    pub fn windows() -> HashMap<u32, String> {
        unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> i32 {
            let map = &mut *(l as *mut HashMap<u32, String>);
            if IsWindowVisible(h) == 0 || !GetWindow(h, GW_OWNER).is_null() { return 1; }
            let mut buf = [0u16; 256];
            let n = GetWindowTextW(h, buf.as_mut_ptr(), 256);
            if n > 0 {
                let mut pid = 0;
                GetWindowThreadProcessId(h, &mut pid);
                map.entry(pid).or_insert_with(|| String::from_utf16_lossy(&buf[..n as usize]));
            }
            1
        }
        let mut map = HashMap::new();
        unsafe { EnumWindows(Some(cb), &mut map as *mut _ as LPARAM) };
        map
    }

    pub fn exe_path(pid: u32) -> Option<String> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() { return None; }
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
            CloseHandle(h);
            (ok != 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
        }
    }

    /// The exe's first large icon as a 32-bit BMP file (browsers show it via a data: URL).
    /// Where Steam is installed, as Steam itself wrote it down.
    pub fn steam_path() -> Option<String> {
        use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
        let w = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let mut buf = [0u16; 1024];
        let mut n = std::mem::size_of_val(&buf) as u32;
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, w("Software\\Valve\\Steam").as_ptr(), w("SteamPath").as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut n) };
        (r == 0 && n > 2).then(|| String::from_utf16_lossy(&buf[..n as usize / 2 - 1]).replace('/', "\\"))
    }

    pub fn icon_bmp(path: &str) -> Option<Vec<u8>> {
        unsafe {
            let mut icon: HICON = std::ptr::null_mut();
            if ExtractIconExW(wide(path).as_ptr(), 0, &mut icon, std::ptr::null_mut(), 1) == 0 || icon.is_null() { return None; }
            let mut info: ICONINFO = std::mem::zeroed();
            let got = GetIconInfo(icon, &mut info) != 0;
            let mut px = vec![0u8; 32 * 32 * 4];
            let mut ok = false;
            if got && !info.hbmColor.is_null() {
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bi.bmiHeader.biWidth = 32; bi.bmiHeader.biHeight = 32; bi.bmiHeader.biPlanes = 1; bi.bmiHeader.biBitCount = 32;
                let dc = GetDC(std::ptr::null_mut());
                ok = GetDIBits(dc, info.hbmColor, 0, 32, px.as_mut_ptr() as _, &mut bi, DIB_RGB_COLORS) == 32;
                ReleaseDC(std::ptr::null_mut(), dc);
            }
            if !info.hbmColor.is_null() { DeleteObject(info.hbmColor as _); }
            if !info.hbmMask.is_null() { DeleteObject(info.hbmMask as _); }
            DestroyIcon(icon);
            if !ok { return None; }
            if px.chunks(4).all(|p| p[3] == 0) { for p in px.chunks_mut(4) { p[3] = 255; } } // old icons carry no alpha
            let mut f = Vec::with_capacity(54 + px.len());
            f.extend_from_slice(b"BM");
            f.extend_from_slice(&((54 + px.len()) as u32).to_le_bytes());
            f.extend_from_slice(&[0, 0, 0, 0]);
            f.extend_from_slice(&54u32.to_le_bytes());
            for v in [40u32, 32, 32] { f.extend_from_slice(&v.to_le_bytes()); }
            f.extend_from_slice(&1u16.to_le_bytes()); f.extend_from_slice(&32u16.to_le_bytes());
            f.extend_from_slice(&[0; 24]);
            f.extend_from_slice(&px);
            Some(f)
        }
    }

    pub fn modules(pid: u32) -> Vec<Module> {
        let mut out = vec![];
        unsafe {
            let mut snap = INVALID_HANDLE_VALUE;
            for _ in 0..3 { snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid); if snap != INVALID_HANDLE_VALUE { break; } }
            if snap == INVALID_HANDLE_VALUE { return out; }
            let mut e: MODULEENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
            let mut ok = Module32FirstW(snap, &mut e);
            while ok != 0 {
                out.push(Module { name: from_wide(&e.szModule), path: from_wide(&e.szExePath), base: e.modBaseAddr as u64, size: e.modBaseSize as u64 });
                ok = Module32NextW(snap, &mut e);
            }
            CloseHandle(snap);
        }
        out
    }

    pub fn open(pid: u32) -> Option<Proc> {
        let h = unsafe { OpenProcess(PROCESS_VM_READ | PROCESS_VM_WRITE | PROCESS_VM_OPERATION | PROCESS_QUERY_INFORMATION, 0, pid) };
        (!h.is_null()).then_some(Proc(h))
    }

    impl Proc {
        pub fn read(&self, addr: u64, buf: &mut [u8]) -> bool {
            let mut n = 0;
            unsafe { ReadProcessMemory(self.0, addr as _, buf.as_mut_ptr() as _, buf.len(), &mut n) != 0 && n == buf.len() }
        }
        pub fn write(&self, addr: u64, b: &[u8]) -> bool {
            let mut n = 0;
            unsafe { WriteProcessMemory(self.0, addr as _, b.as_ptr() as _, b.len(), &mut n) != 0 && n == b.len() }
        }
        /// Committed, writable, non-guard regions; mapped views only when asked (some emulators keep RAM there).
        pub fn regions(&self, mapped: bool) -> Vec<(u64, usize)> {
            let (mut out, mut a) = (vec![], 0u64);
            let writable = PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
            loop {
                let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
                if unsafe { VirtualQueryEx(self.0, a as _, &mut m, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 { break; }
                let kind_ok = m.Type == MEM_PRIVATE || m.Type == MEM_IMAGE || (mapped && m.Type == MEM_MAPPED);
                if m.State == MEM_COMMIT && m.Protect & writable != 0 && m.Protect & PAGE_GUARD == 0 && kind_ok {
                    out.push((m.BaseAddress as u64, m.RegionSize));
                }
                let next = m.BaseAddress as u64 + m.RegionSize as u64;
                if next <= a { break; }
                a = next;
            }
            out
        }
    }

    pub fn elevated() -> bool { unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 } }

    /// 32-bit program running on 64-bit Windows
    pub fn is32(pid: u32) -> bool {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() { return false; }
            let mut w = 0;
            let ok = IsWow64Process(h, &mut w) != 0;
            CloseHandle(h);
            ok && w != 0
        }
    }

    #[repr(C)]
    struct ThreadBasicInfo { exit: i32, teb: u64, client: [usize; 2], affinity: usize, prio: i32, base_prio: i32 }
    #[link(name = "ntdll")]
    extern "system" { fn NtQueryInformationThread(h: HANDLE, class: u32, info: *mut core::ffi::c_void, len: u32, ret: *mut u32) -> i32; }

    /// Top-of-stack address of each thread, oldest thread first (the main thread is THREADSTACK0).
    /// Read from each thread's TEB; a 32-bit game's own TEB sits 0x2000 after the 64-bit one.
    pub fn thread_stacks(pid: u32, p: &Proc, is32: bool) -> Vec<u64> {
        let mut t = vec![];
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snap == INVALID_HANDLE_VALUE { return vec![]; }
            let mut e: THREADENTRY32 = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
            let mut ok = Thread32First(snap, &mut e);
            while ok != 0 {
                if e.th32OwnerProcessID == pid {
                    let h = OpenThread(THREAD_QUERY_INFORMATION, 0, e.th32ThreadID);
                    if !h.is_null() {
                        let mut info: ThreadBasicInfo = std::mem::zeroed();
                        let mut times: [windows_sys::Win32::Foundation::FILETIME; 4] = std::mem::zeroed();
                        let got = NtQueryInformationThread(h, 0, &mut info as *mut _ as _, std::mem::size_of::<ThreadBasicInfo>() as u32, std::ptr::null_mut()) == 0;
                        let [c, x, k, u] = &mut times;
                        GetThreadTimes(h, c, x, k, u);
                        CloseHandle(h);
                        let mut b = [0u8; 8];
                        let top = if !got { None } else if is32 { p.read(info.teb + 0x2000 + 4, &mut b[..4]).then(|| u64::from_le_bytes(b)) } else { p.read(info.teb + 8, &mut b).then(|| u64::from_le_bytes(b)) };
                        if let Some(top) = top { t.push(((times[0].dwHighDateTime as u64) << 32 | times[0].dwLowDateTime as u64, e.th32ThreadID, top)); }
                    }
                }
                ok = Thread32Next(snap, &mut e);
            }
            CloseHandle(snap);
        }
        t.sort();
        t.into_iter().map(|x| x.2).filter(|&b| b != 0).collect()
    }

    /// Relaunch this app elevated ("Run as administrator"); true when the prompt was accepted.
    pub fn relaunch_admin() -> bool {
        let Ok(me) = std::env::current_exe() else { return false };
        let r = unsafe { ShellExecuteW(std::ptr::null_mut(), wide("runas").as_ptr(), wide(&me.to_string_lossy()).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) };
        r as isize > 32
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub struct Proc;
    pub fn processes() -> Vec<ProcRow> { vec![] }
    pub fn windows() -> std::collections::HashMap<u32, String> { Default::default() }
    pub fn exe_path(_: u32) -> Option<String> { None }
    pub fn steam_path() -> Option<String> { None }
    pub fn icon_bmp(_: &str) -> Option<Vec<u8>> { None }
    pub fn modules(_: u32) -> Vec<Module> { vec![] }
    pub fn open(_: u32) -> Option<Proc> { None }
    pub fn relaunch_admin() -> bool { false }
    pub fn elevated() -> bool { false }
    pub fn is32(_: u32) -> bool { false }
    pub fn thread_stacks(_: u32, _: &Proc, _: bool) -> Vec<u64> { vec![] }
    impl Proc {
        pub fn read(&self, _: u64, _: &mut [u8]) -> bool { false }
        pub fn write(&self, _: u64, _: &[u8]) -> bool { false }
        pub fn regions(&self, _: bool) -> Vec<(u64, usize)> { vec![] }
    }
}
pub use imp::*;
