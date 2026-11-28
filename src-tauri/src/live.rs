//! Live memory editing of a running game: pick a process, scan its writable memory
//! (exact / range / unknown value, then increased / decreased / changed ...), write or freeze values.
//! User-mode only: ReadProcessMemory, WriteProcessMemory, VirtualQueryEx, module lists.
use crate::live_os as os;
#[path = "live_ue.rs"]
mod ue;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering::{self, Equal, Greater, Less};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Once};
use tauri::Manager;

const MAX_HITS: usize = 5_000_000; // 24 bytes each, ~120 MB
const SHOWN: usize = 200;
const NEAR: u64 = 4096;
const CHUNK: usize = 4 << 20;
const PAGE: usize = 4096;
/// Unknown-value snapshots bigger than this go to a file instead of RAM.
static SNAP_RAM: AtomicU64 = AtomicU64::new(256 << 20);
static PROG: AtomicU32 = AtomicU32::new(0); // per mille
static CANCEL: AtomicBool = AtomicBool::new(false);
static IOERR: AtomicBool = AtomicBool::new(false);
static SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind { I8, U8, I16, U16, I32, U32, I64, U64, F32, F64, Utf8, Utf16, Aob }
use Kind::*;
const NAMES: [(&str, Kind); 13] = [("i8", I8), ("u8", U8), ("i16", I16), ("u16", U16), ("i32", I32), ("u32", U32), ("i64", I64), ("u64", U64), ("f32", F32), ("f64", F64), ("utf8", Utf8), ("utf16", Utf16), ("aob", Aob)];

/// A value type as the UI names it: "i32", "f64be", "utf16:12", "aob:6".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
/// `x` picks a scale from SCALES: games often store money times 100 (cents) or as a fraction.
struct Spec { k: Kind, be: bool, len: u16, x: u8 }
/// (type suffix, stored value / value the game shows)
const SCALES: [(&str, f64); 5] = [("", 1.0), ("x10", 10.0), ("x100", 100.0), ("x1000", 1000.0), ("d100", 0.01)];
impl Spec {
    fn parse(s: &str) -> Result<Spec, String> {
        let (h, len) = match s.split_once(':') { Some((h, l)) => (h, l.parse().map_err(|_| format!("bad type {s}"))?), None => (s, 0) };
        let (h, be) = h.strip_suffix("be").map_or((h, false), |h| (h, true));
        let (h, x) = SCALES.iter().enumerate().skip(1).find_map(|(i, sc)| h.strip_suffix(sc.0).map(|h| (h, i as u8))).unwrap_or((h, 0));
        let k = NAMES.iter().find(|n| n.0 == h).ok_or(format!("unknown type {s}"))?.1;
        Ok(Spec { k, be, len, x })
    }
    fn id(self) -> String {
        let mut s = NAMES.iter().find(|n| n.1 == self.k).unwrap().0.to_string();
        s += SCALES[self.x as usize].0;
        if self.be { s += "be"; }
        if self.is_bytes() { s += &format!(":{}", self.len); }
        s
    }
    fn scale(self) -> f64 { SCALES[self.x as usize].1 }
    fn is_bytes(self) -> bool { matches!(self.k, Utf8 | Utf16 | Aob) }
    fn size(self) -> usize { match self.k { I8 | U8 => 1, I16 | U16 => 2, I32 | U32 | F32 => 4, I64 | U64 | F64 => 8, _ => self.len as usize } }
    fn align(self) -> usize { if self.is_bytes() { 1 } else { self.size().min(4) } }
    fn label(self) -> &'static str {
        match self.k { I8 | U8 => "1-byte number", I16 | U16 => "2-byte number", I32 | U32 => "4-byte number", I64 | U64 => "8-byte number", F32 | F64 => "decimal number", _ => "text" }
    }
}

#[derive(Clone, Copy, Debug)]
enum N { I(i128), F(f64) }
fn fl(n: N) -> f64 { match n { N::I(i) => i as f64, N::F(x) => x } }
fn ncmp(a: N, b: N) -> Option<Ordering> { match (a, b) { (N::I(x), N::I(y)) => Some(x.cmp(&y)), _ => fl(a).partial_cmp(&fl(b)) } }

/// The number stored in `b` (None for text, too-short input, NaN or infinity).
fn num(s: Spec, b: &[u8]) -> Option<N> {
    macro_rules! g { ($t:ty) => {{ let a = b.get(..std::mem::size_of::<$t>())?.try_into().ok()?; if s.be { <$t>::from_be_bytes(a) } else { <$t>::from_le_bytes(a) } }} }
    let f = |v: f64| v.is_finite().then_some(N::F(v));
    Some(match s.k {
        I8 => N::I(g!(i8) as i128), U8 => N::I(g!(u8) as i128), I16 => N::I(g!(i16) as i128), U16 => N::I(g!(u16) as i128),
        I32 => N::I(g!(i32) as i128), U32 => N::I(g!(u32) as i128), I64 => N::I(g!(i64) as i128), U64 => N::I(g!(u64) as i128),
        F32 => f(g!(f32) as f64)?, F64 => f(g!(f64))?,
        _ => return None,
    })
}

/// The number as stored: the typed one times the spec's scale.
fn scaled(s: Spec, v: &str) -> Result<String, String> {
    let v = v.trim();
    if s.x == 0 || s.is_bytes() { return Ok(v.to_string()); }
    let r = v.parse::<f64>().map_err(|_| format!("\"{v}\" is not a number"))? * s.scale();
    match s.k {
        F32 | F64 => Ok(r.to_string()),
        _ if (r - r.round()).abs() < 1e-6 => Ok((r.round() as i128).to_string()),
        _ => Err(format!("\"{v}\" does not fit a {}", s.label())),
    }
}

fn pnum(s: Spec, v: &str) -> Result<N, String> {
    let v = &scaled(s, v)?;
    match s.k {
        F32 | F64 => v.parse().map(N::F).map_err(|_| format!("\"{v}\" is not a number")),
        _ if !s.is_bytes() => v.parse().map(N::I).map_err(|_| format!("\"{v}\" is not a whole number")),
        _ => Err("That search only works on numbers.".into()),
    }
}

/// Hex bytes with ?? wildcards: "64 00 ?? 00" -> (bytes, mask)
fn aob(v: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let (mut b, mut m) = (vec![], vec![]);
    for t in v.split_whitespace() {
        if t.trim_matches('?').is_empty() { b.push(0); m.push(0); continue; }
        b.push(u8::from_str_radix(t, 16).map_err(|_| format!("\"{t}\" is not a byte. Use hex like 3F, or ?? for any byte."))?);
        m.push(0xFF);
    }
    if b.is_empty() { Err("Type some bytes, like 64 00 ?? 00".into()) } else { Ok((b, m)) }
}

/// Bytes to write for a typed value.
fn encode(s: Spec, v: &str) -> Result<Vec<u8>, String> {
    let t = &scaled(s, v)?;
    let bad = || format!("\"{t}\" does not fit a {}", s.label());
    macro_rules! e { ($t:ty) => {{ let x: $t = t.parse().map_err(|_| bad())?; if s.be { x.to_be_bytes().to_vec() } else { x.to_le_bytes().to_vec() } }} }
    let b = match s.k {
        I8 => e!(i8), U8 => e!(u8), I16 => e!(i16), U16 => e!(u16), I32 => e!(i32), U32 => e!(u32), I64 => e!(i64), U64 => e!(u64), F32 => e!(f32), F64 => e!(f64),
        Utf8 => v.as_bytes().to_vec(),
        Utf16 => v.encode_utf16().flat_map(u16::to_le_bytes).collect(),
        Aob => { let (b, m) = aob(v)?; if m.contains(&0) { return Err("?? can be searched for, not written.".into()); } b }
    };
    if b.is_empty() { Err("Type a value first.".into()) } else { Ok(b) }
}

fn show(s: Spec, b: &[u8]) -> String {
    match s.k {
        Utf8 => String::from_utf8_lossy(b).into_owned(),
        Utf16 => String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        Aob => b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" "),
        _ if s.x != 0 => num(s, b).map_or("not a number".into(), |n| { let v = fl(n) / s.scale(); ((v * 1e6).round() / 1e6).to_string() }),
        _ => match num(s, b) { Some(N::I(i)) => i.to_string(), Some(N::F(x)) if s.k == F32 => (x as f32).to_string(), Some(N::F(x)) => x.to_string(), None => "not a number".into() },
    }
}

/// Half a unit of the last typed decimal: typing 2.5 matches 2.45..2.55, like the game's display rounds.
fn tol(v: &str) -> f64 { 0.5 * 10f64.powi(-(v.trim().split_once('.').map_or(0, |(_, f)| f.len()) as i32)) }

/// One scan test. `cur` is the memory now, `prev` what the previous scan saw there.
enum Rule { Eq(Vec<u8>), Near(f64, f64), Pat(Vec<u8>, Vec<u8>, bool), Gt(N), Lt(N), In(N, N), Any, Inc, Dec, By(N, f64), Changed, Same }
impl Rule {
    fn need(&self, s: Spec) -> usize { match self { Rule::Pat(b, ..) => b.len(), _ => s.size() } }
    fn check(&self, s: Spec, cur: &[u8], prev: &[u8]) -> bool {
        let o = |x: Option<N>, y: Option<N>| x.zip(y).and_then(|(a, b)| ncmp(a, b));
        match self {
            Rule::Eq(w) => cur.starts_with(w),
            Rule::Near(v, t) => num(s, cur).is_some_and(|x| (fl(x) - v).abs() < *t),
            Rule::Pat(w, m, ci) => cur.len() >= w.len() && w.iter().zip(m).zip(cur).all(|((&w, &m), &c)| (if *ci { c.to_ascii_lowercase() } else { c }) & m == w),
            Rule::Gt(n) => o(num(s, cur), Some(*n)) == Some(Greater),
            Rule::Lt(n) => o(num(s, cur), Some(*n)) == Some(Less),
            Rule::In(a, b) => num(s, cur).is_some_and(|x| matches!(ncmp(x, *a), Some(Greater | Equal)) && matches!(ncmp(x, *b), Some(Less | Equal))),
            Rule::Any => true,
            Rule::Inc => o(num(s, cur), num(s, prev)) == Some(Greater),
            Rule::Dec => o(num(s, cur), num(s, prev)) == Some(Less),
            Rule::By(d, t) => match (num(s, cur), num(s, prev), d) {
                (Some(N::I(a)), Some(N::I(b)), N::I(d)) => a - b == *d,
                (Some(a), Some(b), d) => (fl(a) - fl(b) - fl(*d)).abs() < *t,
                _ => false,
            },
            Rule::Changed | Rule::Same => {
                let k = s.size().min(8).min(cur.len()).min(prev.len());
                (cur[..k] == prev[..k]) == matches!(self, Rule::Same)
            }
        }
    }
}

/// Build the test for a scan mode; text and byte patterns also fix the length into the spec.
fn rule(mode: &str, mut s: Spec, v: &str, v2: &str, ci: bool) -> Result<(Spec, Rule), String> {
    let r = match mode {
        "exact" => match s.k {
            F32 | F64 => Rule::Near(fl(pnum(s, v)?), tol(v) * s.scale()),
            Utf8 | Utf16 => {
                let b = encode(s, v)?;
                s.len = b.len() as u16;
                let b = if ci { b.to_ascii_lowercase() } else { b };
                Rule::Pat(b.clone(), vec![0xFF; b.len()], ci)
            }
            Aob => { let (b, m) = aob(v)?; s.len = b.len() as u16; Rule::Pat(b, m, false) }
            _ => Rule::Eq(encode(s, v)?),
        },
        "bigger" => Rule::Gt(pnum(s, v)?),
        "smaller" => Rule::Lt(pnum(s, v)?),
        "between" => { let (a, b) = (pnum(s, v)?, pnum(s, v2)?); if ncmp(a, b) == Some(Greater) { Rule::In(b, a) } else { Rule::In(a, b) } }
        "unknown" => Rule::Any,
        "inc" => Rule::Inc,
        "dec" => Rule::Dec,
        "changed" => Rule::Changed,
        "unchanged" => Rule::Same,
        "incby" | "decby" => {
            let n = pnum(s, v)?;
            let n = if mode == "decby" { match n { N::I(i) => N::I(-i), N::F(x) => N::F(-x) } } else { n };
            Rule::By(n, tol(v) * s.scale())
        }
        _ => return Err(format!("unknown scan {mode}")),
    };
    if s.is_bytes() && !matches!(r, Rule::Pat(..) | Rule::Changed | Rule::Same) {
        return Err("Text and byte searches only support Exact, Changed and Unchanged.".into());
    }
    Ok((s, r))
}

#[derive(Clone, Copy)]
struct H { a: u64, s: Spec, prev: [u8; 8] }
fn hit(a: u64, s: Spec, b: &[u8]) -> H { let mut prev = [0; 8]; let n = b.len().min(8); prev[..n].copy_from_slice(&b[..n]); H { a, s, prev } }

/// Read `buf` at `addr`; if part of it is unreadable, read page by page and say which pages worked.
fn read_lenient(p: &os::Proc, addr: u64, buf: &mut [u8]) -> Option<Vec<bool>> {
    if p.read(addr, buf) { return None; }
    Some(buf.chunks_mut(PAGE).enumerate().map(|(i, c)| { let ok = p.read(addr + (i * PAGE) as u64, c); if !ok { c.fill(0); } ok }).collect())
}
fn good(bad: &Option<Vec<bool>>, i: usize, n: usize) -> bool { bad.as_ref().map_or(true, |v| v[i / PAGE] && v[(i + n - 1) / PAGE]) }

fn regions(p: &os::Proc, mapped: bool, range: Option<(u64, u64)>) -> Vec<(u64, usize)> {
    p.regions(mapped).into_iter().filter_map(|(b, l)| match range {
        Some((lo, hi)) => { let (s, e) = (b.max(lo), (b + l as u64).min(hi)); (s < e).then(|| (s, (e - s) as usize)) }
        None => Some((b, l)),
    }).collect()
}

type Job = (usize, usize, usize); // region, offset, length
fn jobs(regs: &[(u64, usize)]) -> Vec<Job> {
    regs.iter().enumerate().flat_map(|(r, &(_, len))| (0..len).step_by(CHUNK).map(move |o| (r, o, CHUNK.min(len - o)))).collect()
}

/// Run jobs on all cores, results in job order. Updates PROG, stops on CANCEL.
fn par<T: Send>(jobs: &[Job], work: impl Fn(Job, &mut [Vec<u8>; 2]) -> T + Sync) -> Result<Vec<T>, String> {
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let out: Mutex<Vec<Option<T>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16);
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| {
                let mut bufs = [vec![], vec![]];
                loop {
                    let i = next.fetch_add(1, Relaxed);
                    if i >= jobs.len() || CANCEL.load(Relaxed) { break; }
                    let r = work(jobs[i], &mut bufs);
                    out.lock().unwrap()[i] = Some(r);
                    PROG.store(((done.fetch_add(1, Relaxed) + 1) * 1000 / jobs.len()) as u32, Relaxed);
                }
            });
        }
    });
    if CANCEL.load(Relaxed) { return Err("Scan cancelled.".into()); }
    Ok(out.into_inner().unwrap().into_iter().flatten().collect())
}

/// First scan for a typed value: every aligned address that passes one of the rules.
fn first_scan(p: &os::Proc, rules: &[(Spec, Rule)], regs: &[(u64, usize)]) -> Result<(Vec<H>, bool), String> {
    let step = rules.iter().map(|r| r.0.align()).min().unwrap_or(1);
    let over = rules.iter().map(|(s, r)| r.need(*s)).max().unwrap_or(1) - 1; // values crossing a chunk edge
    let count = AtomicUsize::new(0);
    let parts = par(&jobs(regs), |(r, o, n), bufs| {
        let (base, len) = regs[r];
        let rd = (n + over).min(len - o);
        let buf = &mut bufs[0];
        buf.resize(rd, 0);
        let bad = read_lenient(p, base + o as u64, buf);
        let mut out = vec![];
        for i in (0..n).step_by(step) {
            for (s, rule) in rules {
                let need = rule.need(*s);
                if i % s.align() == 0 && i + need <= rd && good(&bad, i, need) && rule.check(*s, &buf[i..], &[]) && count.fetch_add(1, Relaxed) < MAX_HITS {
                    out.push(hit(base + (o + i) as u64, *s, &buf[i..i + need]));
                }
            }
        }
        out
    })?;
    Ok((parts.into_iter().flatten().collect(), count.into_inner() > MAX_HITS))
}

/// Search by name. Scripted games (Lua, JavaScript, Python, many engines' property tables) keep a
/// field's name as a string object, and the slot holding the value sits right beside a pointer to
/// that string (a Lua table node is value then key). So: find the name, find pointers to it, take the
/// numbers next to those pointers. Compiled fields (C++, Unity IL2CPP, plain .NET) keep no name
/// beside the value, so this finds nothing there; the number scan still works.
/// Unreal games keep names apart from values; their property tables are read first (live_ue.rs).
fn name_scan(p: &os::Proc, psz: usize, name: &str, specs: &[Spec], value: Option<&str>) -> Result<(Vec<H>, HashMap<u64, String>), String> {
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let low = name.trim().to_ascii_lowercase();
    if low.len() < 2 || !low.bytes().all(ident) { return Err("Type a name of letters, digits or _, like coins or gold.".into()); }
    let want: Option<Vec<_>> = value.map(|v| specs.iter().filter_map(|&sp| rule("exact", sp, v, "", false).ok()).collect());
    if want.as_ref().is_some_and(|w| w.is_empty()) { return Err(format!("\"{}\" is not a number.", value.unwrap_or("").trim())); }
    let want = want.as_deref();
    let (ue_hits, mut labels) = match (psz, pid_()) { (8, Some(pid)) => ue::props(p, pid, &low, value)?.unwrap_or_default(), _ => Default::default() };
    let regs = regions(p, false, None);
    let pats = [Utf8, Utf16].map(|k| rule("exact", Spec { k, be: false, len: 0, x: 0 }, &low, "", true)).into_iter().collect::<Result<Vec<_>, _>>()?;
    let (found, _) = first_scan(p, &pats, &regs)?;
    // where each whole name starts (the typed name may be part of it: coinCount, m_coins), and its text
    let mut targets: HashMap<u64, String> = HashMap::new();
    for h in found.iter().take(50_000) {
        let w = if h.s.k == Utf16 { 2 } else { 1 };
        let start = h.a.saturating_sub(64 * w as u64);
        let mut buf = vec![0u8; (128 + low.len()) * w];
        read_lenient(p, start, &mut buf);
        let ch = |i: usize| if w == 2 && buf.get(i * 2 + 1) != Some(&0) { 0 } else { *buf.get(i * w).unwrap_or(&0) };
        let m = (h.a - start) as usize / w;
        let (mut a, mut e) = (m, m + low.len());
        while a > 0 && ident(ch(a - 1)) { a -= 1; }
        while e < buf.len() / w && ident(ch(e)) { e += 1; }
        if e - a > 40 { continue; } // part of a longer text, not a field name
        let label: String = (a..e).map(|i| ch(i) as char).collect();
        let at = start + (a * w) as u64;
        for o in (0..=0x30).step_by(4) { targets.entry(at - o).or_insert_with(|| label.clone()); } // string object headers
    }
    if targets.is_empty() { return Ok((ue_hits, labels)); }
    let refs = find_words(p, psz, &regs, |v| targets.contains_key(&v))?;
    let near: [i64; 4] = if psz == 8 { [-16, -8, 8, 16] } else { [-8, -4, 4, 8] };
    let mut hits = vec![];
    for (q, l) in refs.into_iter().map(|(q, v)| (q, &targets[&v])) {
        for d in near {
            let a = q.wrapping_add_signed(d);
            for &s in specs {
                let mut b = [0u8; 8];
                let b = &mut b[..s.size()];
                if a % s.align() as u64 != 0 || labels.contains_key(&a) || !p.read(a, b) { continue; }
                let ok = match want {
                    Some(w) => w.iter().any(|(ws, r)| ws.k == s.k && r.check(s, b, &[])),
                    // no value given: skip pointers and junk so the list starts short
                    None => num(s, b).is_some_and(|n| match n { N::I(i) => i.unsigned_abs() < 1 << 40 && !inside(&regs, i as u64), N::F(f) => f.is_finite() && (f == 0.0 || (1e-3..1e12).contains(&f.abs())) }),
                };
                if ok { labels.insert(a, l.clone()); hits.push(hit(a, s, b)); }
            }
        }
    }
    // exact name first, then shorter names; Unreal's own properties before all
    hits.sort_by_key(|h| { let l = &labels[&h.a]; (!l.eq_ignore_ascii_case(&low), l.len(), h.a) });
    Ok((ue_hits.into_iter().chain(hits).collect(), labels))
}

/// Aligned pointer-size words that pass `hit`, as (address, word), across `regs`.
fn find_words(p: &os::Proc, psz: usize, regs: &[(u64, usize)], hit: impl Fn(u64) -> bool + Sync) -> Result<Vec<(u64, u64)>, String> {
    Ok(par(&jobs(regs), |(r, o, n), bufs| {
        let base = regs[r].0;
        let buf = &mut bufs[0];
        buf.resize(n, 0);
        let bad = read_lenient(p, base + o as u64, buf);
        let mut out = vec![];
        for i in (0..n.saturating_sub(psz - 1)).step_by(psz) {
            let v = if psz == 8 { u64::from_le_bytes(buf[i..i + 8].try_into().unwrap()) } else { u32::from_le_bytes(buf[i..i + 4].try_into().unwrap()) as u64 };
            if good(&bad, i, psz) && hit(v) { out.push((base + (o + i) as u64, v)); }
        }
        out
    })?.into_iter().flatten().collect())
}

/// Next scan over a match list: keep the addresses that pass, remember their new value.
fn rescan(p: &os::Proc, old: &[H], rules: &[(Spec, Option<(Spec, Rule)>)]) -> Result<Vec<H>, String> {
    const PG: u64 = 1 << 16; // read 64 KB once for the (sorted) matches inside it
    let (mut out, mut buf, mut tmp, mut cur, mut ok) = (vec![], vec![0u8; PG as usize], vec![], u64::MAX, false);
    for (n, h) in old.iter().enumerate() {
        if n % 65536 == 0 {
            if CANCEL.load(Relaxed) { return Err("Scan cancelled.".into()); }
            PROG.store((n * 1000 / old.len()) as u32, Relaxed);
        }
        let Some((_, Some((s, r)))) = rules.iter().find(|x| x.0 == h.s) else { continue };
        let need = r.need(*s).max(h.s.size());
        let page = h.a & !(PG - 1);
        if page != cur { cur = page; ok = p.read(page, &mut buf); }
        let i = (h.a - page) as usize;
        let b: &[u8] = if ok && i + need <= buf.len() { &buf[i..i + need] } else { tmp.resize(need, 0); if p.read(h.a, &mut tmp) { &tmp } else { continue } };
        if r.check(*s, b, &h.prev) { out.push(hit(h.a, *s, b)); }
    }
    Ok(out)
}

fn pread(f: &std::fs::File, b: &mut [u8], at: u64) -> bool {
    #[cfg(windows)] use std::os::windows::fs::FileExt;
    #[cfg(unix)] use std::os::unix::fs::FileExt;
    let mut d = 0;
    while d < b.len() {
        #[cfg(windows)] let r = f.seek_read(&mut b[d..], at + d as u64);
        #[cfg(unix)] let r = f.read_at(&mut b[d..], at + d as u64);
        match r { Ok(n) if n > 0 => d += n, _ => return false }
    }
    true
}
fn pwrite(f: &std::fs::File, b: &[u8], at: u64) -> bool {
    #[cfg(windows)] use std::os::windows::fs::FileExt;
    #[cfg(unix)] use std::os::unix::fs::FileExt;
    let mut d = 0;
    while d < b.len() {
        #[cfg(windows)] let r = f.seek_write(&b[d..], at + d as u64);
        #[cfg(unix)] let r = f.write_at(&b[d..], at + d as u64);
        match r { Ok(n) if n > 0 => d += n, _ => return false }
    }
    true
}

/// A copy of every scanned region, in RAM or (when large) in a file under the app's data folder.
enum Store { Mem(Vec<Mutex<Vec<u8>>>), File(Option<std::fs::File>, PathBuf, Vec<u64>) }
impl Store {
    fn new(regs: &[(u64, usize)], dir: &Path) -> Result<Store, String> {
        let total: u64 = regs.iter().map(|r| r.1 as u64).sum();
        if total <= SNAP_RAM.load(Relaxed) { return Ok(Store::Mem(regs.iter().map(|r| Mutex::new(vec![0; r.1])).collect())); }
        std::fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        let me = format!("snapshot-{}-", std::process::id());
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() { // leftovers from a crash
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with("snapshot-") && !n.starts_with(&me) { let _ = std::fs::remove_file(e.path()); }
        }
        let path = dir.join(format!("{me}{}.bin", SEQ.fetch_add(1, Relaxed)));
        let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).map_err(|e| format!("Could not create the snapshot file: {e}"))?;
        let mut at = Vec::with_capacity(regs.len());
        regs.iter().fold(0u64, |o, r| { at.push(o); o + r.1 as u64 });
        Ok(Store::File(Some(f), path, at))
    }
    fn get(&self, r: usize, o: usize, buf: &mut [u8]) {
        match self {
            Store::Mem(v) => buf.copy_from_slice(&v[r].lock().unwrap()[o..o + buf.len()]),
            Store::File(f, _, at) => if !pread(f.as_ref().unwrap(), buf, at[r] + o as u64) { IOERR.store(true, Relaxed) },
        }
    }
    fn put(&self, r: usize, o: usize, data: &[u8]) {
        match self {
            Store::Mem(v) => v[r].lock().unwrap()[o..o + data.len()].copy_from_slice(data),
            Store::File(f, _, at) => if !pwrite(f.as_ref().unwrap(), data, at[r] + o as u64) { IOERR.store(true, Relaxed) },
        }
    }
}
impl Drop for Store {
    fn drop(&mut self) { if let Store::File(f, p, _) = self { drop(f.take()); let _ = std::fs::remove_file(p); } }
}

/// Unknown-value candidates: a snapshot plus one bit per aligned address still in the running.
struct Snap { s: Spec, regs: Vec<(u64, usize)>, masks: Vec<Vec<u64>>, store: Store, count: usize }

/// Take a snapshot; with `old`, keep only the addresses whose change from `old` passes the rule.
fn snap_pass(p: &os::Proc, s: Spec, regs: &[(u64, usize)], old: Option<(&Snap, &Rule)>, dir: &Path) -> Result<Snap, String> {
    let (size, al) = (s.size(), s.align());
    let store = Store::new(regs, dir)?;
    IOERR.store(false, Relaxed);
    let parts = par(&jobs(regs), |(r, o, n), bufs| {
        let (base, len) = regs[r];
        let rd = (n + size - 1).min(len - o);
        let [cur, prev] = bufs;
        cur.resize(rd, 0);
        let bad = read_lenient(p, base + o as u64, cur);
        store.put(r, o, &cur[..n]);
        if let Some((sn, _)) = old { prev.resize(rd, 0); sn.store.get(r, o, prev); }
        let first = o / al; // CHUNK is a multiple of 64 slots, so jobs own whole mask words
        let slots = n.div_ceil(al);
        let (mut words, mut cnt) = (vec![0u64; slots.div_ceil(64)], 0);
        for j in 0..slots {
            let i = j * al;
            if i + size > rd || !good(&bad, i, size) { continue; }
            if let Some((sn, rule)) = old {
                let g = first + j;
                if sn.masks[r][g / 64] >> (g % 64) & 1 == 0 || !rule.check(s, &cur[i..], &prev[i..]) { continue; }
            }
            words[j / 64] |= 1 << (j % 64);
            cnt += 1;
        }
        (r, first / 64, words, cnt)
    })?;
    if IOERR.load(Relaxed) { return Err("Could not write the memory snapshot to disk. Is the disk full?".into()); }
    let mut masks: Vec<Vec<u64>> = regs.iter().map(|r| vec![0; r.1.div_ceil(al).div_ceil(64)]).collect();
    let mut count = 0;
    for (r, w0, words, cnt) in parts { masks[r][w0..w0 + words.len()].copy_from_slice(&words); count += cnt; }
    Ok(Snap { s, regs: regs.to_vec(), masks, store, count })
}

/// Turn a small enough snapshot into a match list.
fn snap_list(sn: &Snap) -> Vec<H> {
    let (size, al) = (sn.s.size(), sn.s.align());
    let (mut out, mut buf) = (Vec::with_capacity(sn.count), vec![]);
    for (r, &(base, len)) in sn.regs.iter().enumerate() {
        for o in (0..len).step_by(CHUNK) {
            let n = CHUNK.min(len - o);
            let (w0, w1) = (o / al / 64, (o + n).div_ceil(al).div_ceil(64));
            if sn.masks[r][w0..w1].iter().all(|&w| w == 0) { continue; }
            let rd = (n + size - 1).min(len - o);
            buf.resize(rd, 0);
            sn.store.get(r, o, &mut buf);
            for (wi, &w) in sn.masks[r][w0..w1].iter().enumerate() {
                let mut w = w;
                while w != 0 {
                    let i = ((w0 + wi) * 64 + w.trailing_zeros() as usize) * al - o;
                    w &= w - 1;
                    out.push(hit(base + (o + i) as u64, sn.s, &buf[i..(i + size).min(rd)]));
                }
            }
        }
    }
    out
}

enum Cands { None, List(Vec<H>), Snap(Snap) }
struct Session { c: Cands, capped: bool }
static S: Mutex<Session> = Mutex::new(Session { c: Cands::None, capped: false });
struct Att { pid: u32, p: Arc<os::Proc> }
static P: Mutex<Option<Att>> = Mutex::new(None);
static FZ: Mutex<Option<HashMap<u64, Vec<u8>>>> = Mutex::new(None);
/// "Keep at least / at most": the freezer pulls the value back inside (number shown, its bytes).
type Bound = Option<(f64, Vec<u8>)>;
static RANGE: Mutex<Option<HashMap<u64, (Spec, Bound, Bound)>>> = Mutex::new(None);
/// The bytes to write when `v` is outside the bounds.
fn outside<'a>(v: f64, lo: &'a Bound, hi: &'a Bound) -> Option<&'a [u8]> {
    match (lo, hi) {
        (Some((m, b)), _) if v < *m => Some(b),
        (_, Some((m, b))) if v > *m => Some(b),
        _ => None,
    }
}
static FREEZER: Once = Once::new();
static LABELS: Mutex<Option<HashMap<u64, String>>> = Mutex::new(None); // name search: address -> field name
static ICONS: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);

fn proc_() -> Result<Arc<os::Proc>, String> {
    P.lock().map_err(|_| "busy")?.as_ref().map(|a| a.p.clone()).ok_or_else(|| "Pick a running game first.".into())
}
fn pid_() -> Option<u32> { P.lock().ok()?.as_ref().map(|a| a.pid) }
fn hex(s: &str) -> Result<u64, String> { u64::from_str_radix(s.trim().trim_start_matches("0x"), 16).map_err(|_| format!("\"{s}\" is not an address")) }

#[derive(Serialize)]
pub struct Hit { addr: String, value: String, kind: String, frozen: bool, #[serde(skip_serializing_if = "Option::is_none")] label: Option<String> }
#[derive(Serialize)]
pub struct ScanResult { count: usize, capped: bool, snapshot: bool, hits: Vec<Hit> }

fn read_show(p: &os::Proc, a: u64, s: Spec) -> String {
    let mut b = vec![0; s.size()];
    if p.read(a, &mut b) { show(s, &b) } else { "?".into() }
}

fn result(p: &os::Proc, s: &Session) -> ScanResult {
    let fz = FZ.lock().ok();
    let frozen = |a: u64| fz.as_ref().and_then(|f| f.as_ref()).is_some_and(|f| f.contains_key(&a));
    let lb = LABELS.lock().ok();
    let label = |a: u64| lb.as_ref().and_then(|l| l.as_ref()).and_then(|l| l.get(&a).cloned());
    match &s.c {
        Cands::List(v) => ScanResult {
            count: v.len(), capped: s.capped, snapshot: false,
            hits: v.iter().take(SHOWN).map(|h| Hit { addr: format!("{:X}", h.a), value: read_show(p, h.a, h.s), kind: h.s.id(), frozen: frozen(h.a), label: label(h.a) }).collect(),
        },
        Cands::Snap(sn) => ScanResult { count: sn.count, capped: false, snapshot: true, hits: vec![] },
        Cands::None => ScanResult { count: 0, capped: false, snapshot: false, hits: vec![] },
    }
}

#[derive(Serialize)]
pub struct ProcInfo { pid: u32, name: String, title: String, exe: String, bits: u8, icon: Option<String>, children: usize }

fn icon(exe: &str) -> Option<String> {
    if exe.is_empty() { return None; }
    let mut g = ICONS.lock().ok()?;
    g.get_or_insert_with(HashMap::new).entry(exe.into())
        .or_insert_with(|| os::icon_bmp(exe).map(|b| format!("data:image/bmp;base64,{}", base64::engine::general_purpose::STANDARD.encode(b)))).clone()
}

/// Programs with a window (or all with `all`); helper processes of the same program
/// (browser/Electron renderers) fold into their parent.
fn list(all: bool) -> Vec<ProcInfo> {
    let rows = os::processes();
    let wins = os::windows();
    let me = std::process::id();
    let by: HashMap<u32, &os::ProcRow> = rows.iter().map(|r| (r.pid, r)).collect();
    let root = |r: &os::ProcRow| {
        let mut r = by[&r.pid];
        for _ in 0..32 { match by.get(&r.parent) { Some(p) if p.pid != r.pid && p.name.eq_ignore_ascii_case(&r.name) => r = p, _ => break } }
        r.pid
    };
    let mut groups: HashMap<u32, (usize, Option<String>)> = HashMap::new();
    for r in &rows {
        let rt = root(r);
        let g = groups.entry(rt).or_default();
        if r.pid == rt { g.1 = wins.get(&r.pid).cloned().or(g.1.take()); } else { g.0 += 1; if g.1.is_none() { g.1 = wins.get(&r.pid).cloned(); } }
    }
    let mut out: Vec<ProcInfo> = rows.iter().filter(|r| r.pid > 4 && r.pid != me && r.parent != me && root(r) == r.pid).filter_map(|r| {
        let (children, title) = groups.get(&r.pid).cloned().unwrap_or_default();
        if !all && title.is_none() { return None; }
        let exe = os::exe_path(r.pid).unwrap_or_default();
        Some(ProcInfo { pid: r.pid, name: r.name.clone(), title: title.unwrap_or_default(), bits: if os::is32(r.pid) { 32 } else { 64 }, icon: icon(&exe), exe, children })
    }).collect();
    out.sort_by_key(|p| (p.title.is_empty(), p.title.to_lowercase(), p.name.to_lowercase()));
    out
}

#[tauri::command]
pub async fn live_processes(all: bool) -> Vec<ProcInfo> { tauri::async_runtime::spawn_blocking(move || list(all)).await.unwrap_or_default() }

const AC: [(&str, &str); 12] = [
    ("easyanticheat", "EasyAntiCheat"), ("start_protected_game", "EasyAntiCheat"), ("beclient", "BattlEye"), ("battleye", "BattlEye"),
    ("beservice", "BattlEye"), ("belauncher", "BattlEye"), ("vgk.sys", "Riot Vanguard"),
    ("npgg", "nProtect GameGuard"), ("gameguard", "nProtect GameGuard"), ("gamemon", "nProtect GameGuard"), ("xigncode", "XIGNCODE3"), ("x3.xem", "XIGNCODE3"),
];
fn anticheat<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<&'static str> {
    names.into_iter().find_map(|n| { let n = n.to_lowercase(); AC.iter().find(|a| n.contains(a.0)).map(|a| a.1) })
}

#[derive(Serialize)]
pub struct Attached { exe: String, bits: u8 }

/// Refuses anti-cheat protected games; an "admin:" error means a restart as administrator may help.
#[tauri::command]
pub fn live_attach(pid: u32) -> Result<Attached, String> {
    let exe = os::exe_path(pid).unwrap_or_default();
    let mut names: Vec<String> = os::modules(pid).into_iter().map(|m| m.name).collect();
    // games started through an anti-cheat launcher (start_protected_game.exe, BELauncher.exe)
    let procs = os::processes();
    let mut cur = pid;
    for _ in 0..3 {
        let Some(r) = procs.iter().find(|r| r.pid == cur) else { break };
        let Some(parent) = procs.iter().find(|x| x.pid == r.parent) else { break };
        names.push(parent.name.clone());
        cur = parent.pid;
    }
    let mut dir = Path::new(&exe).parent();
    for _ in 0..3 { // anti-cheat folders sit next to the exe or near the game's root
        let Some(d) = dir else { break };
        names.extend(std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()));
        dir = d.parent();
    }
    let ac = anticheat(names.iter().map(String::as_str)).or(exe.to_lowercase().contains("riot games").then_some("Riot Vanguard"));
    if let Some(ac) = ac { return Err(format!("This game uses {ac} anti-cheat. Editing it can get your account banned, so Save Editor will not attach to it.")); }
    let p = os::open(pid).ok_or_else(|| if os::elevated() { "Windows protects this program, so it can't be edited.".to_string() } else { "admin:Windows needs administrator rights to edit this program.".to_string() })?;
    *P.lock().map_err(|_| "busy")? = Some(Att { pid, p: Arc::new(p) });
    *FZ.lock().map_err(|_| "busy")? = Some(HashMap::new());
    *RANGE.lock().map_err(|_| "busy")? = Some(HashMap::new());
    if let Ok(mut s) = S.lock() { *s = Session { c: Cands::None, capped: false }; }
    FREEZER.call_once(|| { std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let Ok(p) = proc_() else { continue };
        if let Ok(g) = FZ.lock() { for (a, b) in g.iter().flatten() { p.write(*a, b); } }
        if let Ok(g) = RANGE.lock() {
            for (a, (s, lo, hi)) in g.iter().flatten() {
                if let Some(b) = read_show(&p, *a, *s).parse().ok().and_then(|v| outside(v, lo, hi)) { p.write(*a, b); }
            }
        }
    }); });
    Ok(Attached { bits: if os::is32(pid) { 32 } else { 64 }, exe })
}

#[tauri::command]
pub fn live_detach() {
    if let Ok(mut g) = P.lock() { *g = None; }
    if let Ok(mut g) = FZ.lock() { *g = None; }
    if let Ok(mut g) = RANGE.lock() { *g = None; }
    if let Ok(mut s) = S.lock() { *s = Session { c: Cands::None, capped: false }; }
}

#[tauri::command]
pub fn live_elevate(app: tauri::AppHandle) -> Result<(), String> {
    if os::relaunch_admin() { app.exit(0); Ok(()) } else { Err("The administrator start was cancelled.".into()) }
}

#[derive(Deserialize)]
pub struct ScanArgs {
    kind: String, mode: String, first: bool,
    #[serde(default)] value: String, #[serde(default)] value2: String,
    #[serde(default)] be: bool, #[serde(default)] ci: bool, #[serde(default)] mapped: bool,
    near: Option<String>,
}

#[tauri::command]
pub async fn live_scan(app: tauri::AppHandle, args: ScanArgs) -> Result<ScanResult, String> {
    let dir = app.path().app_local_data_dir().unwrap_or_else(|_| std::env::temp_dir()).join("scan");
    tauri::async_runtime::spawn_blocking(move || scan(&args, &dir)).await.map_err(|e| e.to_string())?
}

fn scan(a: &ScanArgs, dir: &Path) -> Result<ScanResult, String> {
    let p = proc_()?;
    let mut s = S.lock().map_err(|_| "busy")?;
    CANCEL.store(false, Relaxed);
    PROG.store(0, Relaxed);
    let build = |spec: Spec| rule(&a.mode, spec, &a.value, &a.value2, a.ci);
    if a.first {
        if !matches!(a.mode.as_str(), "exact" | "name" | "bigger" | "smaller" | "between" | "unknown") { return Err("Start with Exact, By name, Bigger, Smaller, Between or Unknown value.".into()); }
        let range = a.near.as_deref().and_then(|n| hex(n).ok()).map(|n| (n.saturating_sub(NEAR), n + NEAR));
        let regs = regions(&p, a.mapped, range);
        if let Ok(mut l) = LABELS.lock() { *l = None; }
        let specs: Vec<Spec> = if a.kind == "any" {
            // exact: also the number times 10/100/1000 (fixed point, cents) and, in decimals, divided by 100
            let scales: &[u8] = if a.mode == "exact" { &[0, 1, 2, 3, 4] } else { &[0] };
            // whole numbers: ×10, ×100, ×1000; decimals: ×100 (cents) and ÷100
            let fits = |k: Kind, x: u8| x == 0 || if matches!(k, F32 | F64) { x == 2 || x == 4 } else { x != 4 };
            [I16, I32, I64, F32, F64].iter().flat_map(|&k| scales.iter().filter(move |&&x| fits(k, x)).map(move |&x| Spec { k, be: a.be, len: 0, x })).collect()
        } else { vec![Spec { be: a.be, ..Spec::parse(&a.kind)? }] };
        if a.mode == "name" {
            if specs.iter().any(|s| s.is_bytes()) { return Err("Search by name finds numbers: pick a number type.".into()); }
            // optional "value now" narrows the first pass
            let v = Some(a.value2.trim()).filter(|v| !v.is_empty());
            let (hits, l) = name_scan(&p, psize(pid_().unwrap_or(0)), &a.value, &specs, v)?;
            if let Ok(mut x) = LABELS.lock() { *x = Some(l); }
            s.c = Cands::List(hits);
            s.capped = false;
        } else if a.mode == "unknown" {
            if specs.len() > 1 || specs[0].is_bytes() { return Err("Pick one number type for an unknown value scan.".into()); }
            let sn = snap_pass(&p, specs[0], &regs, None, dir)?;
            s.c = if sn.count <= MAX_HITS { Cands::List(snap_list(&sn)) } else { Cands::Snap(sn) };
            s.capped = false;
        } else {
            let mut err = String::new();
            let rules: Vec<_> = specs.iter().filter_map(|&sp| build(sp).map_err(|e| err = e).ok()).collect();
            if rules.is_empty() { return Err(err); }
            let (hits, capped) = first_scan(&p, &rules, &regs)?;
            s.c = Cands::List(hits);
            s.capped = capped;
        }
    } else {
        if matches!(a.mode.as_str(), "unknown") { return Err("Unknown value is a first scan.".into()); }
        let next = match &s.c {
            Cands::None => return Err("Run a first scan.".into()),
            Cands::List(hits) => {
                let mut specs: Vec<Spec> = vec![];
                for h in hits { if !specs.contains(&h.s) { specs.push(h.s); } }
                let mut err = String::new();
                let rules: Vec<_> = specs.iter().map(|&sp| (sp, build(sp).map_err(|e| err = e).ok())).collect();
                if rules.iter().all(|r| r.1.is_none()) && !specs.is_empty() { return Err(err); }
                Cands::List(rescan(&p, hits, &rules)?)
            }
            Cands::Snap(sn) => {
                let (_, r) = build(sn.s)?;
                let n = snap_pass(&p, sn.s, &sn.regs, Some((sn, &r)), dir)?;
                if n.count <= MAX_HITS { Cands::List(snap_list(&n)) } else { Cands::Snap(n) }
            }
        };
        s.c = next;
    }
    PROG.store(1000, Relaxed);
    Ok(result(&p, &s))
}

#[tauri::command]
pub fn live_progress() -> u32 { PROG.load(Relaxed) }

#[tauri::command]
pub fn live_cancel() { CANCEL.store(true, Relaxed); }

#[tauri::command]
pub fn live_read() -> Result<ScanResult, String> {
    let p = proc_()?;
    let s = S.try_lock().map_err(|_| "A scan is running.")?;
    Ok(result(&p, &s))
}

#[tauri::command]
pub fn live_write(addr: String, kind: String, value: String) -> Result<(), String> {
    let (a, s, p) = (hex(&addr)?, Spec::parse(&kind)?, proc_()?);
    let b = encode(s, &value)?;
    if !p.write(a, &b) { return Err("The game would not accept the new value (the address may be gone).".into()); }
    if let Some(f) = FZ.lock().map_err(|_| "busy")?.as_mut().and_then(|f| f.get_mut(&a)) { *f = b; }
    Ok(())
}

#[tauri::command]
pub fn live_freeze(addr: String, kind: String, on: bool) -> Result<(), String> {
    let (a, s, p) = (hex(&addr)?, Spec::parse(&kind)?, proc_()?);
    let mut g = FZ.lock().map_err(|_| "busy")?;
    let f = g.as_mut().ok_or("Pick a running game first.")?;
    if !on { f.remove(&a); return Ok(()); }
    let mut b = vec![0u8; s.size()];
    if !p.read(a, &mut b) { return Err("Could not read that address.".into()); }
    f.insert(a, b);
    Ok(())
}

/// Keep a number at least `min` and at most `max` (either may be empty); both empty removes it.
#[tauri::command]
pub fn live_range(addr: String, kind: String, min: Option<String>, max: Option<String>) -> Result<(), String> {
    let (a, s) = (hex(&addr)?, Spec::parse(&kind)?);
    if matches!(s.k, Utf8 | Utf16 | Aob) { return Err("Only numbers can be kept in a range.".into()); }
    let bound = |v: Option<String>| -> Result<Bound, String> {
        let Some(v) = v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) else { return Ok(None) };
        let n: f64 = v.parse().map_err(|_| format!("{v} is not a number."))?;
        Ok(Some((n, encode(s, &v)?)))
    };
    let (lo, hi) = (bound(min)?, bound(max)?);
    if let (Some(l), Some(h)) = (&lo, &hi) { if l.0 > h.0 { return Err("The lowest is above the highest.".into()); } }
    let mut g = RANGE.lock().map_err(|_| "busy")?;
    let r = g.as_mut().ok_or("Pick a running game first.")?;
    if lo.is_none() && hi.is_none() { r.remove(&a); } else { r.insert(a, (s, lo, hi)); }
    Ok(())
}

/// Narrow the match list to the addresses the user picked.
#[tauri::command]
pub fn live_keep(addrs: Vec<String>) -> Result<ScanResult, String> {
    let p = proc_()?;
    let mut s = S.try_lock().map_err(|_| "A scan is running.")?;
    let keep: Vec<u64> = addrs.iter().filter_map(|a| hex(a).ok()).collect();
    if let Cands::List(v) = &mut s.c { v.retain(|h| keep.contains(&h.a)); }
    s.capped = false;
    Ok(result(&p, &s))
}

/// A saved value found by name, located again after a restart: the places named `name` holding `value`.
#[tauri::command]
pub async fn live_by_name(name: String, kind: String, value: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (p, sp) = (proc_()?, Spec::parse(&kind)?);
        let _g = S.try_lock().map_err(|_| "A scan is running.")?; // shares PROG/CANCEL with scans
        let (hits, l) = name_scan(&p, psize(pid_().unwrap_or(0)), &name, &[sp], Some(&value))?;
        // a label is the name, then the Unreal object in brackets
        Ok(hits.iter().filter(|h| l[&h.a].split(" (").next().is_some_and(|n| n.eq_ignore_ascii_case(&name))).map(|h| format!("{:X}", h.a)).collect())
    }).await.map_err(|e| e.to_string())?
}

/// Current values of saved entries: [address, type] pairs.
#[tauri::command]
pub fn live_values(items: Vec<(String, String)>) -> Vec<String> {
    let Ok(p) = proc_() else { return vec![] };
    items.iter().map(|(a, k)| match (hex(a), Spec::parse(k)) { (Ok(a), Ok(s)) => read_show(&p, a, s), _ => "?".into() }).collect()
}

#[tauri::command]
pub fn live_pid() -> Option<u32> { pid_() }

#[derive(Serialize)]
pub struct Loc { module: String, offset: String }

/// The module (exe/dll) an address sits in, so it can be found again after a restart.
#[tauri::command]
pub fn live_locate(addr: String) -> Option<Loc> {
    let a = hex(&addr).ok()?;
    os::modules(pid_()?).into_iter().find(|m| a >= m.base && a < m.base + m.size).map(|m| Loc { offset: format!("{:X}", a - m.base), module: m.name })
}

fn inside(regs: &[(u64, usize)], v: u64) -> bool { let i = regs.partition_point(|r| r.0 <= v); i > 0 && v < regs[i - 1].0 + regs[i - 1].1 as u64 }
fn psize(pid: u32) -> usize { if os::is32(pid) { 4 } else { 8 } }

/// 32 bytes either side of a value, to find a moved value again. The value itself and anything
/// that looks like a pointer (different every run) become ??.
fn signature(p: &os::Proc, psz: usize, a: u64, size: usize) -> Option<String> {
    const W: usize = 32;
    let mut b = vec![0u8; 2 * W + size];
    if a < W as u64 || !p.read(a - W as u64, &mut b) { return None; }
    let regs = p.regions(true);
    let mut wild: Vec<bool> = (0..b.len()).map(|i| (W..W + size).contains(&i)).collect();
    let k0 = (psz - ((a - W as u64) % psz as u64) as usize) % psz;
    for k in (k0..=b.len() - psz).step_by(psz) {
        let mut w = [0u8; 8];
        w[..psz].copy_from_slice(&b[k..k + psz]);
        if inside(&regs, u64::from_le_bytes(w)) { wild[k..k + psz].fill(true); }
    }
    Some(b.iter().zip(&wild).map(|(x, &w)| if w { "??".into() } else { format!("{x:02X}") }).collect::<Vec<_>>().join(" "))
}
#[tauri::command]
pub fn live_signature(addr: String, kind: String) -> Option<String> {
    let (a, s, p, pid) = (hex(&addr).ok()?, Spec::parse(&kind).ok()?, proc_().ok()?, pid_()?);
    signature(&p, psize(pid), a, s.size())
}

/// A pointer path: read the pointer at module+offset, add the first offset, read again ... ends at the value.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PathRow { module: String, offset: String, offs: Vec<String> }

fn follow(p: &os::Proc, psz: usize, mut a: u64, offs: &[u64]) -> Option<u64> {
    for o in offs {
        let mut b = [0u8; 8];
        if !p.read(a, &mut b[..psz]) { return None; }
        let v = u64::from_le_bytes(b);
        if v < 0x10000 { return None; } // null or near-null: this path is stale
        a = v.checked_add(*o)?;
    }
    Some(a)
}

/// Where a pointer path may start: a game module (offset counts up from its start) or the top of a
/// thread's stack, THREADSTACKn (offset counts down), for values only a running function holds.
struct Base { name: String, lo: u64, hi: u64, at: u64, down: bool, system: bool }
const STACK_SPAN: u64 = 0x10000;
fn bases(p: &os::Proc, pid: u32) -> Vec<Base> {
    // Windows' own DLLs hold heap bookkeeping pointers that lead anywhere; .NET Framework's runtime also lives under Windows
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
    let mut v: Vec<Base> = os::modules(pid).into_iter().map(|m| {
        let l = m.path.to_lowercase();
        Base { system: l.starts_with(&windir) && !l.contains(r"\microsoft.net\"), lo: m.base, hi: m.base + m.size, at: m.base, down: false, name: m.name }
    }).collect();
    v.extend(os::thread_stacks(pid, p, os::is32(pid)).into_iter().enumerate()
        .map(|(i, top)| Base { name: format!("THREADSTACK{i}"), lo: top.saturating_sub(STACK_SPAN), hi: top, at: top, down: true, system: false }));
    v.sort_by_key(|b| b.lo);
    v
}
fn base_at(bases: &[Base], name: &str, off: u64) -> Option<u64> {
    bases.iter().find(|b| b.name.eq_ignore_ascii_case(name)).map(|b| if b.down { b.at.wrapping_sub(off) } else { b.at + off })
}
/// Where a saved path starts in this run.
fn path_addr(p: &os::Proc, psz: usize, bases: &[Base], x: &PathRow) -> Option<u64> {
    let offs: Option<Vec<u64>> = x.offs.iter().map(|o| hex(o).ok()).collect();
    follow(p, psz, base_at(bases, &x.module, hex(&x.offset).ok()?)?, &offs?)
}

/// Pointer scan: paths from the game's modules (exe/dlls, same layout every run) through up to
/// 5 pointers to `target`, each pointing at most 4 KB before the next step. Games that keep values
/// in a script runtime (Mono, .NET, Lua, Python) sit deeper, so a miss retries 7 deep with 8 KB steps.
/// Shortest first.
fn pointer_paths(p: &os::Proc, pid: u32, target: u64) -> Result<Vec<PathRow>, String> {
    let psz = psize(pid);
    let regs = p.regions(false);
    let mods = bases(p, pid);
    let parts = par(&jobs(&regs), |(r, o, n), bufs| {
        let base = regs[r].0;
        let buf = &mut bufs[0];
        buf.resize(n, 0);
        let bad = read_lenient(p, base + o as u64, buf);
        let mut out = vec![];
        for i in (0..(n + 1).saturating_sub(psz)).step_by(psz) {
            let mut w = [0u8; 8];
            w[..psz].copy_from_slice(&buf[i..i + psz]);
            let v = u64::from_le_bytes(w);
            if v != 0 && good(&bad, i, psz) && inside(&regs, v) { out.push((v, base + (o + i) as u64)); }
        }
        out
    })?;
    let mut ptrs: Vec<(u64, u64)> = parts.into_iter().flatten().collect(); // (points to, stored at)
    ptrs.sort_unstable();
    let module_of = |a: u64| { let i = mods.partition_point(|m| m.lo <= a); (i > 0 && a < mods[i - 1].hi).then(|| &mods[i - 1]) };
    let search = |depth: usize, max_off: u64| {
    let (mut found, mut level, mut seen, mut extra) = (vec![], vec![(target, vec![])], std::collections::HashSet::new(), 1);
    for _ in 0..depth {
        if CANCEL.load(Relaxed) { break; }
        let mut next = vec![];
        for (t, offs) in &level {
            let from = ptrs.partition_point(|x| x.0 < t.saturating_sub(max_off));
            for &(v, a) in ptrs[from..].iter().take_while(|x| x.0 <= *t) {
                let mut o: Vec<u64> = vec![t - v];
                o.extend(offs);
                match module_of(a) {
                    Some(m) if m.system => {}
                    Some(m) => if follow(p, psz, a, &o) == Some(target) {
                        let off = if m.down { m.at - a } else { a - m.at };
                        // stack frames are many and less stable: keep a few, never let them end the search
                        if !m.down || found.iter().filter(|x: &&PathRow| x.module.starts_with("THREADSTACK")).count() < 20 {
                            found.push(PathRow { module: m.name.clone(), offset: format!("{off:X}"), offs: o.iter().map(|x| format!("{x:X}")).collect() });
                        }
                    },
                    None => if next.len() < 20_000 && seen.insert(a) { next.push((a, o)); },
                }
            }
        }
        // one level past the first hits: runtimes (Mono, .NET) often have their stable chains one jump deeper
        if found.iter().any(|x| !x.module.starts_with("THREADSTACK")) { if extra == 0 || found.len() >= 200 { break; } extra -= 1; }
        if next.is_empty() { break; }
        level = next;
    }
    found
    };
    let mut found = search(5, 0x1000);
    if found.iter().all(|x| x.module.starts_with("THREADSTACK")) { found.extend(search(7, 0x2000)); found.dedup_by(|a, b| a.module == b.module && a.offset == b.offset && a.offs == b.offs); }
    // module paths before stack paths (a stack frame only matches while the game is at the same spot)
    found.sort_by_key(|x: &PathRow| (x.module.starts_with("THREADSTACK"), x.offs.len(), x.offs.iter().map(|o| hex(o).unwrap_or(0)).max()));
    let (stack, mut found): (Vec<PathRow>, Vec<PathRow>) = found.into_iter().partition(|x| x.module.starts_with("THREADSTACK"));
    found.truncate(80);
    found.extend(stack.into_iter().take(20));
    Ok(found)
}

#[tauri::command]
pub async fn live_paths(addr: String) -> Result<Vec<PathRow>, String> {
    let (a, p, pid) = (hex(&addr)?, proc_()?, pid_().ok_or("Pick a running game first.")?);
    tauri::async_runtime::spawn_blocking(move || { CANCEL.store(false, Relaxed); pointer_paths(&p, pid, a) }).await.map_err(|e| e.to_string())?
}

/// Pointer rescan: the saved paths that still lead to `addr` in this run. Paths that survive a
/// restart are the reliable ones (runtimes like Mono/.NET shuffle the rest).
#[tauri::command]
pub fn live_paths_still(paths: Vec<PathRow>, addr: String) -> Result<Vec<PathRow>, String> {
    let (a, p, pid) = (hex(&addr)?, proc_()?, pid_().ok_or("Pick a running game first.")?);
    let b = bases(&p, pid);
    Ok(paths.into_iter().filter(|x| path_addr(&p, psize(pid), &b, x) == Some(a)).collect())
}

#[derive(Serialize)]
pub struct Resolved { addr: String, sure: bool }

/// Address of a saved entry in the running game: module + offset, else where most of its pointer
/// paths agree, else a unique signature match. `sure` is false when the paths disagree or only the
/// signature matched, so the UI can ask the user to check the number.
#[tauri::command]
pub async fn live_resolve(module: Option<String>, offset: Option<String>, sig: Option<String>, paths: Option<Vec<PathRow>>, kind: Option<String>, last: Option<String>) -> Result<Resolved, String> {
    tauri::async_runtime::spawn_blocking(move || resolve(module, offset, sig, paths.unwrap_or_default(), kind, last)).await.map_err(|e| e.to_string())?
}
fn resolve(module: Option<String>, offset: Option<String>, sig: Option<String>, paths: Vec<PathRow>, kind: Option<String>, last: Option<String>) -> Result<Resolved, String> {
    let pid = pid_().ok_or("Pick a running game first.")?;
    let p = proc_()?;
    let b = bases(&p, pid);
    if let (Some(m), Some(o)) = (&module, &offset) {
        return Ok(Resolved { addr: format!("{:X}", base_at(&b, m, hex(o)?).ok_or(format!("{m} is not loaded"))?), sure: true });
    }
    // (address, votes, first path index): most paths agreeing wins, then the shortest path
    let mut votes: Vec<(u64, usize, usize)> = vec![];
    for (i, path) in paths.iter().enumerate() {
        let Some(a) = path_addr(&p, psize(pid), &b, path) else { continue };
        if !p.read(a, &mut [0u8; 1]) { continue; }
        match votes.iter_mut().find(|v| v.0 == a) { Some(v) => v.1 += 1, None => votes.push((a, 1, i)) }
    }
    if let Some(&(a, n, _)) = votes.iter().max_by_key(|v| (v.1, std::cmp::Reverse(v.2))) {
        let total: usize = votes.iter().map(|v| v.1).sum();
        let majority = votes.len() == 1 || n * 2 > total;
        // Scripted games (Lua, Mono) move tables between runs, so many paths can agree on the wrong spot.
        // The last value seen decides: the one candidate holding it wins; a winner holding something else is unsure.
        let (Some(l), Some(s)) = (&last, kind.as_deref().and_then(|k| Spec::parse(k).ok())) else { return Ok(Resolved { addr: format!("{a:X}"), sure: majority }) };
        let m: Vec<u64> = votes.iter().map(|v| v.0).filter(|&c| read_show(&p, c, s) == *l).collect();
        if let [c] = m[..] { return Ok(Resolved { addr: format!("{c:X}"), sure: true }); }
        return Ok(Resolved { addr: format!("{a:X}"), sure: majority && m.contains(&a) });
    }
    let (b, m) = aob(&sig.ok_or("Not found. The game may not have loaded it yet.")?)?;
    let size = kind.as_deref().and_then(|k| Spec::parse(k).ok()).map_or(4, |s| s.size());
    let at = b.len().saturating_sub(size) / 2; // signatures are symmetric around the value
    let s = Spec { k: Aob, be: false, len: b.len() as u16, x: 0 };
    let (hits, _) = first_scan(&p, &[(s, Rule::Pat(b, m, false))], &regions(&p, false, None))?;
    match hits.len() {
        1 => Ok(Resolved { addr: format!("{:X}", hits[0].a + at as u64), sure: false }),
        0 => Err("Not found. The game may not have loaded it yet.".into()),
        n => Err(format!("Found {n} places that look the same; scan for it again.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sp(s: &str) -> Spec { Spec::parse(s).unwrap() }
    fn r(mode: &str, s: &str, v: &str) -> Rule { rule(mode, sp(s), v, "", false).unwrap().1 }

    #[test]
    fn range_pulls_back_inside() {
        let (lo, hi): (Bound, Bound) = (Some((100.0, vec![1])), Some((999.0, vec![2])));
        assert_eq!(outside(50.0, &lo, &hi), Some(&[1u8][..]));
        assert_eq!(outside(5000.0, &lo, &hi), Some(&[2u8][..]));
        assert_eq!(outside(500.0, &lo, &hi), None);
        assert_eq!(outside(-1.0, &None, &hi), None);
        assert_eq!(show(sp("i32"), &encode(sp("i32"), "100").unwrap()).parse::<f64>().unwrap(), 100.0); // freezer compares what read_show prints
    }

    #[test]
    fn types_and_values() {
        for id in ["i8", "u16", "i32be", "f64", "utf16:6", "aob:3"] { assert_eq!(sp(id).id(), id); }
        assert_eq!(encode(sp("i32be"), "1").unwrap(), [0, 0, 0, 1]);
        assert_eq!(encode(sp("u16"), "65535").unwrap(), [255, 255]);
        assert!(encode(sp("u8"), "300").is_err() && encode(sp("i32"), "x").is_err() && encode(sp("aob:2"), "01 ??").is_err());
        assert_eq!(show(sp("f32"), &2.5f32.to_le_bytes()), "2.5");
        assert_eq!(show(sp("u32"), &u32::MAX.to_le_bytes()), "4294967295");
        assert_eq!(show(sp("i32"), &u32::MAX.to_le_bytes()), "-1");
        assert_eq!(show(sp("utf16:4"), &[b'H', 0, b'i', 0]), "Hi");
    }
    #[test]
    fn scan_rules() {
        let f = sp("f32");
        assert!(r("exact", "f32", "2.5").check(f, &2.54f32.to_le_bytes(), &[]) && !r("exact", "f32", "2.5").check(f, &2.56f32.to_le_bytes(), &[]));
        let i = sp("i32");
        let (b10, b7) = (10i32.to_le_bytes(), 7i32.to_le_bytes());
        assert!(r("exact", "i32", "10").check(i, &b10, &[]));
        assert!(r("bigger", "i32", "9").check(i, &b10, &[]) && !r("smaller", "i32", "9").check(i, &b10, &[]));
        assert!(rule("between", i, "12", "8", false).unwrap().1.check(i, &b10, &[]));
        assert!(r("dec", "i32", "").check(i, &b7, &b10) && !r("inc", "i32", "").check(i, &b7, &b10));
        assert!(r("decby", "i32", "3").check(i, &b7, &b10) && !r("incby", "i32", "3").check(i, &b7, &b10));
        assert!(r("changed", "i32", "").check(i, &b7, &b10) && r("unchanged", "i32", "").check(i, &b7, &b7));
        assert!(r("incby", "f64", "0.5").check(sp("f64"), &1.5f64.to_le_bytes(), &1.0f64.to_le_bytes()));
        assert!(!r("inc", "f32", "").check(f, &f32::NAN.to_le_bytes(), &1f32.to_le_bytes()));
        let (s, t) = rule("exact", sp("utf8"), "HeRo", "", true).unwrap();
        assert!(s.len == 4 && t.check(s, b"hero!", &[]) && !t.check(s, b"herb", &[]));
        let (s, t) = rule("exact", sp("aob"), "DE ?? EF", "", false).unwrap();
        assert!(s.len == 3 && t.check(s, &[0xDE, 0x11, 0xEF], &[]) && !t.check(s, &[0xDE, 0x11, 0xEE], &[]));
        assert!(rule("bigger", sp("utf8"), "1", "", false).is_err());
    }
    #[test]
    fn spots_anticheat() {
        assert_eq!(anticheat(["kernel32.dll", "EasyAntiCheat_EOS.dll"]), Some("EasyAntiCheat"));
        assert_eq!(anticheat(["BEClient_x64.dll"]), Some("BattlEye"));
        assert_eq!(anticheat(["explorer.exe", "start_protected_game.exe"]), Some("EasyAntiCheat"));
        assert_eq!(anticheat(["game.exe", "UnityPlayer.dll", "steam_api64.dll"]), None);
    }

    // tests that scan this process run one at a time: a parallel test's buffers would hold copies of their values
    static SERIAL: Mutex<()> = Mutex::new(());
    #[cfg(windows)]
    pub(super) fn me() -> (os::Proc, std::sync::MutexGuard<'static, ()>) { (os::open(std::process::id()).unwrap(), SERIAL.lock().unwrap_or_else(|e| e.into_inner())) }
    #[cfg(windows)]
    fn near(p: &os::Proc, a: u64) -> Vec<(u64, usize)> { regions(p, false, Some((a - 64, a + 64))) }

    #[cfg(windows)]
    #[test]
    fn finds_and_writes_own_memory() {
        let secret = Box::new(0x5EED_1234i32);
        let (p, _g) = me();
        let i = sp("i32");
        let rules = [rule("exact", i, "1592594996", "", false).unwrap()];
        let (hits, _) = first_scan(&p, &rules, &regions(&p, false, None)).unwrap();
        let a = &*secret as *const i32 as u64;
        assert!(hits.iter().any(|h| h.a == a));
        assert!(first_scan(&p, &rules, &near(&p, a)).unwrap().0.iter().any(|h| h.a == a)); // the rule's own bytes may sit next to it on the heap
        assert!(p.write(a, &77i32.to_le_bytes()));
        let next = rescan(&p, &hits, &[(i, Some(rule("exact", i, "77", "", false).unwrap()))]).unwrap();
        assert_eq!(next.iter().map(|h| h.a).collect::<Vec<_>>(), vec![a]);
        assert_eq!(unsafe { std::ptr::read_volatile(&*secret) }, 77);
    }

    #[cfg(windows)]
    #[test]
    fn unknown_value_then_decreased_in_ram_and_on_disk() {
        let dir = std::env::temp_dir().join(format!("savedit-test-{}", std::process::id()));
        let (p, _g) = me();
        for ram in [u64::MAX, 0] {
            SNAP_RAM.store(ram, Relaxed);
            let v = Box::new([500i32; 32]);
            let a = v.as_ptr() as u64 + 40; // element 10
            let s = sp("i32");
            let regs = near(&p, a);
            let sn = snap_pass(&p, s, &regs, None, &dir).unwrap();
            assert!(sn.count >= 32);
            assert_eq!(matches!(sn.store, Store::File(..)), ram == 0);
            unsafe { std::ptr::write_volatile(a as *mut i32, 480) };
            let n = snap_pass(&p, s, &regs, Some((&sn, &Rule::Dec)), &dir).unwrap();
            // other test threads share the heap, so a neighbour may also have dropped
            let l = snap_list(&n);
            assert!(l.iter().any(|h| (h.a, i32::from_le_bytes(h.prev[..4].try_into().unwrap())) == (a, 480)), "{} hits", n.count);
            std::hint::black_box(&v);
        }
        SNAP_RAM.store(256 << 20, Relaxed);
        assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0), 0, "snapshot files are removed");
    }

    #[cfg(windows)]
    #[test]
    fn decimals_text_bytes_and_big_endian() {
        let d = Box::new(1234.5678f64);
        let t: Box<[u16]> = "Sir Galahad".encode_utf16().collect();
        let be = Box::new(0x0102_0304u32.to_be());
        let (p, _g) = me();
        let one = |kind: &str, v: &str, a: u64| {
            let (s, r) = rule("exact", sp(kind), v, "", true).unwrap();
            first_scan(&p, &[(s, r)], &near(&p, a)).unwrap().0.iter().any(|h| h.a == a)
        };
        assert!(one("f64", "1234.57", &*d as *const f64 as u64));
        assert!(one("utf16", "sir galahad", t.as_ptr() as u64));
        assert!(one("aob", "53 00 69 00 ?? 00 20 00", t.as_ptr() as u64));
        assert!(one("u32be", "16909060", &*be as *const u32 as u64));
        assert!(!one("u32", "16909060", &*be as *const u32 as u64));
        std::hint::black_box((&d, &t, &be));
    }

    #[cfg(windows)]
    #[test]
    fn module_offset_for_static_data() {
        static MARK: [u8; 4] = *b"SVED";
        let a = MARK.as_ptr() as u64;
        let m = os::modules(std::process::id()).into_iter().find(|m| a >= m.base && a < m.base + m.size).expect("static data is inside the test exe");
        assert!(m.name.to_lowercase().ends_with(".exe"));
        std::hint::black_box(&MARK);
    }

    #[cfg(windows)]
    #[test]
    fn pointer_path_survives_a_move() {
        use std::sync::atomic::AtomicPtr;
        static ROOT: AtomicPtr<[u64; 4]> = AtomicPtr::new(std::ptr::null_mut());
        let inner: &'static mut [u64; 4] = Box::leak(Box::new([1, 2, 0xC0FFEE, 3]));
        let outer: &'static mut [u64; 4] = Box::leak(Box::new([9, inner as *mut _ as u64, 9, 9]));
        ROOT.store(outer, Relaxed);
        let ((p, _g), pid) = (me(), std::process::id());
        let target = &inner[2] as *const u64 as u64;
        let paths = pointer_paths(&p, pid, target).unwrap();
        let path = paths.iter().find(|x| x.offs == ["8", "10"]).unwrap_or_else(|| panic!("static -> outer+8 -> inner+16 in {paths:?}"));
        // "restart": the value moves to a new heap block, the path still finds it
        let moved: &'static mut [u64; 4] = Box::leak(Box::new([1, 2, 0xC0FFEE, 3]));
        outer[1] = moved as *mut _ as u64;
        let base = os::modules(pid).into_iter().find(|m| m.name == path.module).unwrap().base + hex(&path.offset).unwrap();
        assert_eq!(follow(&p, 8, base, &[8, 16]), Some(&moved[2] as *const u64 as u64));
        // the signature hides the pointer-looking neighbours and the value
        let sig = signature(&p, 8, &outer[2] as *const u64 as u64, 8).unwrap();
        assert!(sig.split(' ').skip(24).take(8).all(|b| b == "??"), "pointer at outer[1] is wild: {sig}");
        std::hint::black_box((&ROOT, &inner));
    }

    #[cfg(windows)]
    #[test]
    fn stack_held_value_has_a_thread_stack_path() {
        // a heap value whose only pointer is a local variable of a running thread
        let (tx, rx) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let t = std::thread::spawn(move || {
            let local: Box<[u64; 4]> = Box::new([5, 6, 0xBEEF_F00D, 7]);
            let held = std::hint::black_box(&local);
            tx.send(&held[2] as *const u64 as u64).unwrap();
            wait.recv().unwrap();
            std::hint::black_box(held);
        });
        let target = rx.recv().unwrap();
        let ((p, _g), pid) = (me(), std::process::id());
        let paths = pointer_paths(&p, pid, target).unwrap();
        // THREADSTACKn numbers shift when other tests' threads exit, so read the bases right after the scan
        let b = bases(&p, pid);
        assert!(b.iter().any(|x| x.name == "THREADSTACK0"), "main thread stack is a base");
        let st: Vec<_> = paths.iter().filter(|x| x.module.starts_with("THREADSTACK")).collect();
        assert!(st.iter().any(|x| path_addr(&p, 8, &b, x) == Some(target)), "no working stack path in {paths:?}");
        go.send(()).unwrap();
        t.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn finds_a_value_by_its_name() {
        // like a Lua table node: value, type tag, then a pointer to the key's string object (0x18 header, then text)
        let mut k = [0u8; 48];
        k[0x18..0x18 + 11].copy_from_slice(b"playerCoins");
        let key = Box::new(k);
        let node: Box<[u64; 3]> = Box::new([7_913_427, 0x13, key.as_ptr() as u64]);
        let a = node.as_ptr() as u64;
        let ((p, _g), pid) = (me(), std::process::id());
        let (hits, labels) = name_scan(&p, psize(pid), "COINS", &[sp("i64")], None).unwrap();
        assert!(hits.iter().any(|h| h.a == a), "value next to the name");
        assert_eq!(labels[&a], "playerCoins");
        // the test's own copies of the number and name sit around too, so check it is found, not alone
        let (hits, labels) = name_scan(&p, psize(pid), "coins", &[sp("i64")], Some("7913427")).unwrap();
        assert!(hits.iter().any(|h| h.a == a), "{} hits, none at the node", hits.len());
        assert!(hits.iter().all(|h| read_show(&p, h.a, sp("i64")) == "7913427" && labels.contains_key(&h.a)));
        assert!(name_scan(&p, 8, "a b", &[sp("i64")], None).is_err());
        std::hint::black_box((&key, &node));
    }

    #[test]
    fn scaled_values_read_and_write_as_the_game_shows_them() {
        let c = sp("i32x100");
        assert_eq!(c.id(), "i32x100");
        assert_eq!(sp("f64x100be").id(), "f64x100be");
        let (s, r) = rule("exact", c, "1500", "", false).unwrap();
        assert!(r.check(s, &150_000i32.to_le_bytes(), &[]));
        assert_eq!(show(c, &150_050i32.to_le_bytes()), "1500.5");
        assert_eq!(encode(c, "12.34").unwrap(), 1234i32.to_le_bytes());
        assert!(encode(c, "1.234").is_err(), "not a whole number of cents");
        let d = sp("f64x100");
        let (s, r) = rule("exact", d, "1337792474", "", false).unwrap();
        assert!(r.check(s, &133_779_247_400f64.to_le_bytes(), &[]));
        assert_eq!(show(sp("f32d100"), &13.5f32.to_le_bytes()), "1350");
        let (s, r) = rule("incby", c, "5", "", false).unwrap();
        assert!(r.check(s, &1500i32.to_le_bytes(), &1000i32.to_le_bytes()));
    }

    #[test]
    fn lists_processes() {
        #[cfg(windows)]
        assert!(list(true).iter().any(|p| p.name.eq_ignore_ascii_case("explorer.exe") || p.name.eq_ignore_ascii_case("svchost.exe")));
    }
}
