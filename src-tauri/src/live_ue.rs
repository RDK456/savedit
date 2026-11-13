//! Unreal Engine 4.23+ and 5: find a value by its property name (Wallet, Coins) with plain memory
//! reads. Unreal keeps every name once, in a name pool, and refers to it by index (FName), so the
//! generic name search sees no pointer to it. Here: find the pool, find the properties carrying the
//! name (their type and offset inside the object), then the live objects of that class.
//! Layouts are the engine's own (UObjectBase, FField/FProperty since 4.25, UProperty before).
use super::*;
use std::collections::HashSet;

const BLOCK: usize = 2 << 16; // a name pool block: 64K slots of 2 bytes
const NONE_BYTE: &str = "?? 01 4E 6F 6E 65 ?? 03 42 79 74 65 50 72 6F 70 65 72 74 79"; // entries 0 and 1: None, ByteProperty
const MARK: [u16; 12] = [66, 121, 116, 101, 80, 114, 111, 112, 101, 114, 116, 121]; // L"ByteProperty", in every Unreal exe

/// The pool's blocks; an FName index is block << 16 | offset / 2.
pub(super) struct Names { blocks: Vec<u64> }
static CACHE: Mutex<Option<(u32, Option<Arc<Names>>)>> = Mutex::new(None);

fn rd<const N: usize>(p: &os::Proc, a: u64) -> Option<[u8; N]> { let mut b = [0u8; N]; p.read(a, &mut b).then_some(b) }
fn u64_(p: &os::Proc, a: u64) -> Option<u64> { rd::<8>(p, a).map(u64::from_le_bytes) }
fn u32_(p: &os::Proc, a: u64) -> Option<u32> { rd::<4>(p, a).map(u32::from_le_bytes) }
fn i32_(p: &os::Proc, a: u64) -> Option<i32> { rd::<4>(p, a).map(i32::from_le_bytes) }

impl Names {
    pub(super) fn name(&self, p: &os::Proc, idx: u32) -> Option<String> {
        let at = *self.blocks.get((idx >> 16) as usize)? + (idx & 0xFFFF) as u64 * 2;
        let h = u16::from_le_bytes(rd::<2>(p, at)?);
        let len = (h >> 6) as usize;
        if len == 0 || len > 1024 { return None; }
        if h & 1 == 1 {
            let mut b = vec![0u8; len * 2];
            p.read(at + 2, &mut b).then(|| String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()))
        } else {
            let mut b = vec![0u8; len];
            p.read(at + 2, &mut b).then(|| String::from_utf8_lossy(&b).into_owned())
        }
    }
    /// Every (index, name) whose name contains `low` (lowercase), names of code identifiers only.
    fn find(&self, p: &os::Proc, low: &str) -> Vec<(u32, String)> {
        let mut out = vec![];
        let mut buf = vec![0u8; BLOCK];
        for (bi, &b) in self.blocks.iter().enumerate() {
            read_lenient(p, b, &mut buf);
            let mut o = 0;
            while o + 2 <= BLOCK {
                let h = u16::from_le_bytes([buf[o], buf[o + 1]]);
                let (len, wide) = ((h >> 6) as usize, h & 1 == 1);
                if len == 0 { break; }
                let size = 2 + len * if wide { 2 } else { 1 };
                if !wide && len <= 40 && o + size <= BLOCK {
                    let t = &buf[o + 2..o + size];
                    if t.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_') && t.to_ascii_lowercase().windows(low.len()).any(|w| w == low.as_bytes()) {
                        out.push(((bi as u32) << 16 | (o / 2) as u32, String::from_utf8_lossy(t).into_owned()));
                    }
                }
                o += (size + 1) & !1;
            }
        }
        out
    }
}

fn exe(pid: u32) -> Option<(u64, u64)> {
    os::modules(pid).into_iter().find(|m| m.name.to_ascii_lowercase().ends_with(".exe")).map(|m| (m.base, m.base + m.size))
}

/// The name pool of an Unreal game, cached per process; None for other games.
pub(super) fn names(p: &os::Proc, pid: u32) -> Option<Arc<Names>> {
    if let Some((cp, n)) = CACHE.lock().ok()?.as_ref() { if *cp == pid && n.is_some() { return n.clone(); } }
    let n = find_names(p, pid).map(Arc::new); // not found is not cached: the game may still be loading
    if let Ok(mut c) = CACHE.lock() { *c = Some((pid, n.clone())); }
    n
}
fn find_names(p: &os::Proc, pid: u32) -> Option<Names> {
    let (lo, hi) = exe(pid)?;
    // cheap check first: only Unreal exes carry the engine's built-in names
    let mark: Vec<u8> = MARK.iter().flat_map(|c| c.to_le_bytes()).collect();
    let mut buf = vec![0u8; CHUNK + mark.len()];
    let found = (lo..hi).step_by(CHUNK).any(|a| {
        let n = (buf.len() as u64).min(hi - a) as usize;
        read_lenient(p, a, &mut buf[..n]);
        buf[..n].windows(mark.len()).any(|w| w == mark)
    });
    if !found { return None; }
    let (b, m) = aob(NONE_BYTE).ok()?;
    let s = Spec { k: Aob, be: false, len: b.len() as u16, x: 0 };
    let (hits, _) = first_scan(p, &[(s, Rule::Pat(b, m, false))], &regions(p, false, None)).ok()?;
    let exe_regs = regions(p, false, Some((lo, hi)));
    for h in hits.iter().take(16) {
        // the pool's Blocks[0] lives in the exe's data and points at the first block
        for (at, _) in find_words(p, 8, &exe_regs, |v| v == h.a).ok()? {
            let blocks: Vec<u64> = (0..8192).map_while(|i| u64_(p, at + i * 8).filter(|&b| b > 0xFFFF && p.read(b, &mut [0u8; 2]))).collect();
            if !blocks.is_empty() { return Some(Names { blocks }); }
        }
    }
    None
}

fn spec_of(t: &str) -> Option<Spec> {
    let k = match t {
        "IntProperty" => I32, "Int64Property" => I64, "UInt32Property" => U32, "UInt64Property" => U64,
        "Int16Property" => I16, "UInt16Property" => U16, "Int8Property" => I8, "ByteProperty" => U8,
        "FloatProperty" => F32, "DoubleProperty" => F64, _ => return None,
    };
    Some(Spec { k, be: false, len: 0, x: 0 })
}

struct Prop { name: String, off: u64, s: Spec }

/// Values whose property name contains `low`, in live objects. `value` narrows by the number now.
/// Returns None when the game is not Unreal (or its tables were not found).
pub(super) fn props(p: &os::Proc, pid: u32, low: &str, value: Option<&str>) -> Result<Option<(Vec<H>, HashMap<u64, String>)>, String> {
    let Some(nm) = names(p, pid) else { return Ok(None) };
    let Some((lo, hi)) = exe(pid) else { return Ok(None) };
    let code = |a: u64| u64_(p, a).is_some_and(|v| (lo..hi).contains(&v)); // a UObject or FField starts with a vtable in the exe
    let found = nm.find(p, low);
    if found.is_empty() { return Ok(Some((vec![], HashMap::new()))); }
    let ids: HashSet<u64> = found.iter().map(|f| f.0 as u64).collect(); // FName = index + number 0
    let regs = regions(p, false, None);
    // properties: the FName sits at +0x28 of an FField (4.25+) or +0x18 of a UProperty (UObject)
    let mut owners: HashMap<u64, Vec<Prop>> = HashMap::new();
    for (a, v) in find_words(p, 8, &regs, |v| ids.contains(&v))? {
        let pname = found.iter().find(|f| f.0 as u64 == v).map(|f| f.1.clone()).unwrap_or_default();
        // (base, owner at, dim, size, offset, type name)
        let field = || -> Option<(u64, u64, Spec)> {
            let b = a.checked_sub(0x28)?;
            let t = nm.name(p, u32_(p, u64_(p, b + 8)?)?)?;
            Some((b, u64_(p, b + 0x10)?, spec_of(&t)?)).filter(|_| code(b))
                .filter(|_| u32_(p, b + 0x38) == Some(1) && i32_(p, b + 0x3C) == Some(spec_of(&t).unwrap().size() as i32))
                .map(|(b, o, s)| (o, i32_(p, b + 0x4C).unwrap_or(-1) as u64, s))
        };
        let uprop = || -> Option<(u64, u64, Spec)> {
            let b = a.checked_sub(0x18)?;
            let t = nm.name(p, u32_(p, u64_(p, b + 0x10)?.wrapping_add(0x18))?)?;
            Some((b, u64_(p, b + 0x20)?, spec_of(&t)?)).filter(|_| code(b))
                .filter(|_| i32_(p, b + 0x30) == Some(1) && i32_(p, b + 0x34) == Some(spec_of(&t).unwrap().size() as i32))
                .map(|(b, o, s)| (o, i32_(p, b + 0x44).unwrap_or(-1) as u64, s))
        };
        if let Some((owner, off, s)) = field().or_else(uprop) {
            if off < 0x10_0000 && code(owner) { owners.entry(owner).or_default().push(Prop { name: pname, off, s }); }
        }
    }
    // live objects: UObjectBase is vtable, flags, index, class (+0x10), name (+0x18), outer.
    // A Blueprint subclass names the owner as its SuperStruct (+0x40 in UStruct): follow 3 levels.
    let mut class_props: HashMap<u64, u64> = owners.keys().map(|&o| (o, o)).collect(); // class -> owner holding the props
    let mut objs: Vec<(u64, u64)> = vec![];
    let mut seen = HashSet::new();
    let mut next: HashSet<u64> = owners.keys().copied().collect();
    for _ in 0..3 {
        if next.is_empty() { break; }
        let t = std::mem::take(&mut next);
        for (a, c) in find_words(p, 8, &regs, |v| t.contains(&v))? {
            let (obj, sub) = (a - 0x10, a - 0x40);
            // an FField's Owner also points at the class; its +8 is an FFieldClass named ...Property
            let field = || u64_(p, obj + 8).and_then(|k| nm.name(p, u32_(p, k)?)).is_some_and(|n| n.ends_with("Property"));
            if code(obj) && u32_(p, obj + 0xC).is_some_and(|i| i < 1 << 26) && !field() && seen.insert(obj) { objs.push((obj, c)); }
            let is_class = || u64_(p, sub + 0x10).and_then(|m| nm.name(p, u32_(p, m.wrapping_add(0x18))?)).is_some_and(|n| n.ends_with("Class"));
            if code(sub) && !class_props.contains_key(&sub) && is_class() { class_props.insert(sub, class_props[&c]); next.insert(sub); }
        }
    }
    let (mut hits, mut labels) = (vec![], HashMap::new());
    for (obj, c) in objs {
        let Some(o) = nm.name(p, u32_(p, obj + 0x18).unwrap_or(u32::MAX)) else { continue };
        if o.starts_with("Default__") || class_props.contains_key(&obj) { continue; } // class defaults and the classes themselves
        for pr in &owners[&class_props[&c]] {
            let a = obj.wrapping_add(pr.off);
            let mut b = [0u8; 8];
            let b = &mut b[..pr.s.size()];
            if labels.contains_key(&a) || !p.read(a, b) { continue; }
            if let Some(v) = value { if !rule("exact", pr.s, v, "", false).is_ok_and(|(s, r)| r.check(s, b, &[])) { continue; } }
            labels.insert(a, format!("{} ({o})", pr.name));
            hits.push(hit(a, pr.s, b));
        }
    }
    hits.sort_by_key(|h| { let l = &labels[&h.a]; let n = l.split(" (").next().unwrap_or(""); (!n.eq_ignore_ascii_case(low), n.len(), h.a) });
    Ok(Some((hits, labels)))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    static BLOCKS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
    static WIDE: [u16; 12] = MARK;

    /// A miniature Unreal heap: name pool, an FProperty "PlayerWallet" on BP_Hero_C, a Blueprint
    /// subclass, live objects of both and the class default object.
    #[test]
    fn finds_an_unreal_property_by_name() {
        let mut block = vec![0u8; BLOCK].into_boxed_slice();
        let mut o = 0;
        let mut put = |n: &str| { let i = (o / 2) as u64; block[o..o + 2].copy_from_slice(&(((n.len() as u16) << 6) | 2).to_le_bytes()); block[o + 2..o + 2 + n.len()].copy_from_slice(n.as_bytes()); o += (2 + n.len() + 1) & !1; i };
        let names: Vec<u64> = ["None", "ByteProperty", "IntProperty", "BlueprintGeneratedClass", "BP_Hero_C", "Default__BP_Hero_C", "BP_Hero_C_0", "PlayerWallet", "BP_Hero2_C", "BP_Hero2_C_3"].iter().map(|n| put(n)).collect();
        BLOCKS[0].store(block.as_ptr() as u64, Relaxed);
        let vt = &BLOCKS as *const _ as u64; // any address in the exe stands in for a vtable
        let fclass = Box::new([names[2]]);
        let meta = Box::new([vt, 0, 0, names[3]]);
        let owner = Box::new([vt, 0, meta.as_ptr() as u64, names[4], 0, 0, 0, 0, 0, 0]);
        let sub = Box::new([vt, 0, meta.as_ptr() as u64, names[8], 0, 0, 0, 0, owner.as_ptr() as u64, 0]);
        let mut field = [0u64; 12];
        (field[0], field[1], field[2], field[5]) = (vt, fclass.as_ptr() as u64, owner.as_ptr() as u64, names[7]);
        field[7] = 1 | (4 << 32); // ArrayDim 1, ElementSize 4
        field[9] = 0x30 << 32; // Offset_Internal at +0x4C
        let field = Box::new(field);
        let obj = |cls: u64, name: u64, v: u64| Box::new([vt, 7 << 32, cls, name, 0, 0, v, 0]);
        let (hero, cdo, hero2) = (obj(owner.as_ptr() as u64, names[6], 1_338_112_474), obj(owner.as_ptr() as u64, names[5], 5), obj(sub.as_ptr() as u64, names[9], 77));
        let ((p, _g), pid) = (super::super::tests::me(), std::process::id());
        if let Ok(mut c) = CACHE.lock() { *c = None; }
        let (hits, labels) = props(&p, pid, "wallet", None).unwrap().expect("Unreal tables found");
        let at = |b: &[u64; 8]| b.as_ptr() as u64 + 0x30;
        assert_eq!(labels.get(&at(&hero)).map(String::as_str), Some("PlayerWallet (BP_Hero_C_0)"));
        assert_eq!(labels.get(&at(&hero2)).map(String::as_str), Some("PlayerWallet (BP_Hero2_C_3)"), "Blueprint subclass");
        assert!(!labels.contains_key(&at(&cdo)), "class defaults are skipped");
        assert!(hits.iter().all(|h| h.s.k == I32));
        // stray copies of the test's objects can sit on the heap too: check the value filter, not the count
        let (hits, labels) = props(&p, pid, "wallet", Some("1338112474")).unwrap().unwrap();
        assert!(hits.iter().any(|h| h.a == at(&hero)));
        assert!(hits.iter().all(|h| labels[&h.a] == "PlayerWallet (BP_Hero_C_0)"));
        std::hint::black_box((&WIDE, &block, &fclass, &meta, &owner, &sub, &field, &cdo));
    }
}
