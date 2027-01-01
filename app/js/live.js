// Live game: pick a running program, find a value in its memory, change or lock it while it runs.
const live = { procs: null, all: false, filter: '', pid: null, name: '', exe: '', bits: 64, kind: 'i32', mode: 'exact', value: '', value2: '', be: false, ci: true, mapped: false,
  res: null, busy: false, busyText: '', prog: 0, err: '', timer: 0, verdict: {}, tags: null, near: null, entries: [], guide: false,
  around: null, keys: [], keyCount: 0, compact: false, presets: [], helper: false, skipped: new Set(), pick: new Set(), epick: new Set(), undo: [] };
const LIVE_KINDS = [['i32', 'Whole number, 4 bytes (most games)'], ['any', 'Any number type'], ['f32', 'Decimal (float)'], ['f64', 'Decimal (double)'],
  ['i16', 'Whole number, 2 bytes'], ['u8', 'Whole number, 1 byte'], ['i64', 'Whole number, 8 bytes'], ['u32', 'Positive whole number, 4 bytes'],
  ['u16', 'Positive whole number, 2 bytes'], ['u64', 'Positive whole number, 8 bytes'], ['i8', 'Signed number, 1 byte'],
  ['utf8', 'Text (UTF-8)'], ['utf16', 'Text (UTF-16, most Windows games)'], ['aob', 'Bytes, like 64 00 ?? 00']];
const SHORT = { i8: '1-byte', u8: '1-byte', i16: '2-byte', u16: '2-byte', i32: '4-byte', u32: '4-byte', i64: '8-byte', u64: '8-byte', f32: 'Float', f64: 'Double', utf8: 'Text', utf16: 'Text', aob: 'Bytes' };
const FIRST_MODES = [['exact', 'Exact value'], ['name', 'By name (coins, gold…)'], ['bigger', 'Bigger than'], ['smaller', 'Smaller than'], ['between', 'Between'], ['unknown', 'Unknown starting value']];
const NEXT_MODES = [['exact', 'Exact value'], ['dec', 'Decreased'], ['inc', 'Increased'], ['decby', 'Decreased by'], ['incby', 'Increased by'], ['changed', 'Changed'], ['unchanged', 'Unchanged'],
  ['bigger', 'Bigger than'], ['smaller', 'Smaller than'], ['between', 'Between']];
const NO_VALUE = ['unknown', 'inc', 'dec', 'changed', 'unchanged'];
const base = k => k.split(':')[0].replace(/be$/, '').replace(/(x10|x100|x1000|d100)$/, '');
// how the game's number is stored, when it is not stored as shown: "×100" for cents
const SCALE = { x10: '×10', x100: '×100', x1000: '×1000', d100: '÷100' };
const scaleOf = k => SCALE[k.split(':')[0].replace(/be$/, '').match(/(x10|x100|x1000|d100)$/)?.[0]] || '';
const textKind = k => ['utf8', 'utf16', 'aob'].includes(base(k));
const call = (cmd, args) => window.__TAURI__.core.invoke(cmd, args);
const q = sel => $('page').querySelector(sel);

function openLive() {
  view = 'live';
  $('search').value = '';
  renderAll();
  if (!live.pid) loadProcs();
}
async function loadProcs() {
  live.procs = null; renderLive();
  try { live.procs = await call('live_processes', { all: live.all }); } catch (e) { live.procs = []; live.err = String(e); }
  renderLive();
}
const renderLive = () => { if (view === 'live') { const t = $('page').scrollTop; renderPage(); $('page').scrollTop = t; } };

// ---- saved entries, kept per game exe ----
const entryKey = () => 'live-entries:' + (live.exe || live.name).toLowerCase();
function loadEntries() { try { return JSON.parse(localStorage.getItem(entryKey()) || '[]'); } catch { return []; } }
function saveEntries() { try { localStorage.setItem(entryKey(), JSON.stringify(live.entries.map(({ addr, value, note, unsure, hist, ...e }) => e))); } catch { /* private mode: entries last this session */ } setKeys(); }
// Ctrl+Alt+1..9 lock / unlock saved values 1..9, even while the game has focus
async function setKeys() {
  const n = live.pid ? Math.min(live.entries.length, 9) : 0;
  if (n === live.keyCount) return;
  live.keyCount = n;
  live.keys = await call('live_hotkeys', { count: n }).catch(() => []);
}
async function hotkey(n) {
  if (n > 10) return quickSet(n - 10);
  const e = live.entries[n - 1];
  if (!e?.addr || e.unsure) return message(e ? `${e.name} is not found yet, so Ctrl+Alt+${n} does nothing.` : '');
  const on = !e.frozen;
  try { await call('live_freeze', { addr: e.addr, kind: e.kind, on }); } catch (x) { return message(String(x)); }
  Object.assign(e, { frozen: on, lockValue: on ? e.value : null });
  saveEntries();
  message(`${e.name} ${on ? `locked at ${e.value}` : 'unlocked'}.`);
  renderLive();
}
async function quickSet(n) {
  const e = live.entries[n - 1];
  if (!e?.addr || e.unsure) return message(e ? `${e.name} is not found yet.` : '');
  if (e.quick == null) return message(`${e.name} has no hotkey value. Tick it, type a value in the bar and press Hotkey value.`);
  await keepOld([e]);
  try { await call('live_write', { addr: e.addr, kind: e.kind, value: e.quick }); } catch (x) { return message(String(x)); }
  if (e.frozen) e.lockValue = e.quick;
  saveEntries();
  message(`${e.name} set to ${e.quick}.`);
}
window.__TAURI__?.event.listen('hotkey', ev => hotkey(ev.payload));
const keyName = i => live.keys.includes(i + 1) ? `Ctrl+Alt+${i + 1}` : '';

// ---- presets: saved states of several values, applied in one click ----
const presetKey = () => 'live-presets:' + (live.exe || live.name).toLowerCase();
function loadPresets() { try { return JSON.parse(localStorage.getItem(presetKey()) || '[]'); } catch { return []; } }
function savePresets() { try { localStorage.setItem(presetKey(), JSON.stringify(live.presets)); } catch { /* lasts this session */ } }
async function applyPreset(p) {
  const items = p.items.map(x => [x, live.entries.find(e => e.name === x.name && e.addr && !e.unsure)]).filter(([, e]) => e);
  await keepOld(items.map(([, e]) => e));
  let bad = 0;
  for (const [x, e] of items) {
    try {
      if (x.value != null && x.value !== '?') await call('live_write', { addr: e.addr, kind: e.kind, value: x.value });
      await call('live_freeze', { addr: e.addr, kind: e.kind, on: !!x.frozen });
      await setRange(e, x.min, x.max);
      Object.assign(e, { frozen: !!x.frozen, lockValue: x.frozen ? x.value : null, min: x.min || null, max: x.max || null });
    } catch { bad++; }
  }
  saveEntries();
  const missing = p.items.length - items.length;
  message(`${p.name}: applied to ${plural(items.length - bad, 'value')}${missing ? `; ${missing} not found yet` : ''}${bad ? `; ${bad} failed` : ''}.`);
  renderLive();
}

// ---- sharing saved values: a file per game, without addresses (they change every run) ----
const exeName = () => (live.exe || live.name || 'game').split(/[\\/]/).pop();
async function exportEntries() {
  const text = JSON.stringify(JSON.parse(shareText()), null, 1);
  try {
    const name = `${exeName().replace(/\.exe$/i, '')} values.json`;
    const path = await call('save_dialog', { current: name });
    if (!path) return;
    await window.__TAURI__.core.invoke('write_file', new TextEncoder().encode(text), { headers: { 'x-path': encodeURIComponent(path) } });
    message(`Saved ${plural(live.entries.length, 'value')} to ${path.split(/[\\/]/).pop()}. Share it with anyone playing the same version.`);
  } catch (e) { message(`Could not export: ${e}`); }
}
const shareText = () => JSON.stringify({ app: 'savedit', game: exeName(), entries: live.entries.map(({ addr, value, note, unsure, hist, frozen, lockValue, min, max, quick, ...e }) => e) });
async function copyEntries() {
  try { await navigator.clipboard.writeText(shareText()); message(`Copied ${plural(live.entries.length, 'value')}. Paste them in a chat; others press Paste.`); }
  catch (e) { message(`Could not copy: ${e.message || e}`); }
}
// reading the clipboard needs a permission prompt; a paste into a box does not
function pasteEntries() {
  const box = el('textarea', { class: 'paste-box', rows: 2, 'aria-label': 'Paste copied values here', placeholder: 'Press Ctrl+V here to add values someone copied. Esc to cancel.' });
  box.onpaste = async e => {
    e.preventDefault();
    try { await importData(JSON.parse(e.clipboardData.getData('text'))); }
    catch (x) { message(`Could not paste: ${x instanceof SyntaxError ? 'that is not copied values' : x.message || x}`); }
    box.remove();
  };
  box.onkeydown = e => { if (e.key === 'Escape') box.remove(); };
  box.onblur = () => box.remove();
  q('.live-saved').after(box);
  box.focus();
}
// A Cheat Engine table (.CT) lists module+offset addresses and pointer offsets; those become saved values.
// Its scripts (Auto Assembler, Lua) are skipped and never run; fixed addresses only work for one run, so they are skipped too.
const CT_KIND = { '4 Bytes': 'i32', '2 Bytes': 'i16', 'Byte': 'u8', '8 Bytes': 'i64', 'Float': 'f32', 'Double': 'f64' };
function parseCT(text) {
  const x = new DOMParser().parseFromString(text, 'application/xml');
  if (x.querySelector('parsererror') || !x.querySelector('CheatTable')) throw Error('this is not a Cheat Engine table');
  const entries = [], skipped = { script: 0, type: 0, fixed: 0 };
  const kid = (n, tag) => [...n.children].find(c => c.tagName === tag);
  const walk = (list, group) => {
    for (const c of [...list.children].filter(c => c.tagName === 'CheatEntry')) {
      const name = (kid(c, 'Description')?.textContent || 'Value').replace(/^"|"$/g, '').trim();
      const type = kid(c, 'VariableType')?.textContent.trim();
      const addr = kid(c, 'Address')?.textContent.trim().replace(/"/g, '');
      const sub = kid(c, 'CheatEntries');
      if (sub) walk(sub, name);
      if (type === 'Auto Assembler Script' || kid(c, 'AssemblerScript')) { skipped.script++; continue; }
      if (!addr) continue;
      const kind = CT_KIND[type];
      if (!kind) { skipped.type++; continue; }
      const m = /^([^+]+\.(?:exe|dll))\s*\+\s*(?:0x)?([0-9a-f]+)$/i.exec(addr);
      if (!m) { skipped.fixed++; continue; }
      const offs = [...(kid(c, 'Offsets')?.children || [])].map(o => o.textContent.trim().replace(/^0x/i, '')).reverse(); // CE lists the last offset first
      if (offs.some(o => !/^[0-9a-f]+$/i.test(o))) { skipped.fixed++; continue; }
      const at = { module: m[1].trim(), offset: m[2].toUpperCase() };
      entries.push({ name, kind, ...(offs.length ? { paths: [{ ...at, offs: offs.map(o => o.toUpperCase()) }] } : at), ...(group ? { group } : {}) });
    }
  };
  walk(x.querySelector('CheatTable > CheatEntries') || x.documentElement, '');
  return { entries, skipped };
}
async function importEntries() {
  try {
    const f = await platform.open();
    if (!f) return;
    const text = new TextDecoder().decode(f.bytes);
    if (/\.ct$/i.test(f.name) || text.trimStart().startsWith('<')) {
      const { entries, skipped } = parseCT(text);
      await importData({ app: 'savedit', entries });
      const why = [skipped.script && plural(skipped.script, 'script') + ' (never run)', skipped.type && `${skipped.type} of other types`, skipped.fixed && `${skipped.fixed} at fixed addresses`].filter(Boolean);
      if (why.length) message(`${$('stMsg').textContent} Skipped ${why.join(', ')}.`);
      return;
    }
    await importData(JSON.parse(text));
  } catch (e) { message(`Could not import: ${e.message || e}`); }
}
async function importData(data) {
  {
    if (data?.app !== 'savedit' || !Array.isArray(data.entries)) throw Error('this is not a Save Editor values file');
    const same = (a, b) => a.name === b.name && a.kind === b.kind;
    const add = data.entries.filter(x => typeof x?.kind === 'string' && typeof x?.name === 'string' && !live.entries.some(e => same(e, x))).map(({ min, max, ...x }) => ({ ...x, frozen: false }));
    live.entries.push(...add);
    saveEntries();
    message(`Imported ${plural(add.length, 'value')}${data.game && data.game.toLowerCase() !== exeName().toLowerCase() ? ` made for ${data.game}` : ''}.`);
    await resolveEntries();
  }
}

// ---- memory around a value: neighbours are often related (lives next to health, ammo next to clips) ----
const AROUND_KINDS = [['i32', '4-byte'], ['f32', 'Float'], ['i16', '2-byte'], ['u8', '1-byte'], ['i64', '8-byte'], ['f64', 'Double']];
const SIZE = { i8: 1, u8: 1, i16: 2, u16: 2, i32: 4, u32: 4, f32: 4, i64: 8, u64: 8, f64: 8 };
function lookAround(addr, kind, name) {
  const k = SIZE[base(kind)] && !scaleOf(kind) ? base(kind) : 'i32';
  live.around = { addr, kind: k, name, values: {}, locked: {}, names: {} };
  renderLive();
  aroundTick().then(() => q('#liveAround')?.scrollIntoView({ block: 'start' }));
}
function aroundAddrs() {
  const a = live.around, step = SIZE[a.kind], at = BigInt('0x' + a.addr), n = Math.max(8, Math.round(64 / step));
  return Array.from({ length: 2 * n + 1 }, (_, i) => { const off = (i - n) * step; return { off, addr: (at + BigInt(off)).toString(16).toUpperCase() }; });
}
async function aroundTick() {
  const a = live.around;
  if (!a) return;
  const rows = aroundAddrs(), vals = await call('live_values', { items: rows.map(r => [r.addr, a.kind]) }).catch(() => []);
  rows.forEach((r, i) => { a.values[r.addr] = vals[i] ?? '?'; fill(`input[data-around="${r.addr}"]`, a.values[r.addr]); });
}
function aroundView() {
  const a = live.around;
  const kind = el('select', { class: 'live-select', 'aria-label': 'Read the values as', onchange: () => { a.kind = kind.value; a.values = {}; renderLive(); aroundTick(); } }, opt(AROUND_KINDS, a.kind));
  // a lock is per address and type: unlock before reading as another type
  if (Object.values(a.locked).some(Boolean)) kind.disabled = true;
  const hex = n => (n < 0 ? '−' : '+') + Math.abs(n).toString(16).toUpperCase().padStart(2, '0');
  return [el('h2', { class: 'live-h', id: 'liveAround' }, `Around ${a.name}`),
    el('div', { class: 'live-bar' }, el('span', { class: 'more' }, 'Values stored next to it. Change one in the game to see which it is. Read them as'), kind,
      el('button', { class: 'btn dark', onclick: async () => { for (const [ad, on] of Object.entries(a.locked)) if (on) await call('live_freeze', { addr: ad, kind: a.kind, on: false }).catch(() => {}); live.around = null; renderLive(); } }, icon('x'), 'Close')),
    table(['Offset', 'Value', 'Lock', 'Your name for it', ''], aroundAddrs().map(r => el('tr', { class: r.off === 0 ? 'here' : null },
      el('td', { class: 'name mono' }, r.off === 0 ? `${a.name}` : hex(r.off), el('span', { class: 'loc' }, r.addr)),
      el('td', {}, valueBox(r.addr, a.kind, a.values[r.addr] ?? '', 'data-around')),
      el('td', {}, lockBox(r.addr, a.kind, !!a.locked[r.addr], on => { a.locked[r.addr] = on; })),
      el('td', {}, r.off === 0 ? null : el('input', { type: 'text', class: 'live-input short', placeholder: 'Name', value: a.names[r.addr] || '', 'aria-label': `Name for ${hex(r.off)}`,
        oninput: e => { a.names[r.addr] = e.target.value; } })),
      el('td', { class: 'act' }, r.off === 0 ? null : el('button', { class: 'link', onclick: () => addEntry({ addr: r.addr, kind: a.kind, value: a.values[r.addr], label: a.names[r.addr]?.trim() || `${a.name} ${hex(r.off)}` }) }, 'Save')))))];
}

// ---- small always-on-top window with the saved values ----
async function setCompact(on) {
  try { await call('live_compact', { on }); } catch (e) { return message(String(e)); }
  live.compact = on;
  document.body.classList.toggle('compact', on);
  renderLive();
}
function compactView() {
  const sheet = el('div', { class: 'sheet compact-sheet' });
  if (!live.entries.length) sheet.append(el('p', { class: 'more' }, 'No saved values yet. Go back to the full window and Save some.'));
  for (const [i, e] of live.entries.entries()) sheet.append(live.entries.some(x => x.group) && (i === 0 || (e.group || '') !== (live.entries[i - 1].group || '')) ? el('h2', { class: 'mini-grp' }, e.group || 'No group') : '', el('div', { class: 'mini' },
    el('div', { class: 'mini-name' }, e.name, keyName(i) ? el('span', { class: 'live-sub' }, keyName(i)) : null),
    e.addr && !e.unsure ? valueBox(e.addr, e.kind, e.value ?? '', 'data-entry', v => { if (e.frozen) { e.lockValue = v; saveEntries(); } }) : el('span', { class: 'live-sub' }, e.unsure ? 'Not sure: check in the full window' : 'Not found'),
    e.addr && !e.unsure ? lockBox(e.addr, e.kind, e.frozen, on => { e.frozen = on; e.lockValue = on ? e.value : null; saveEntries(); }) : el('span')));
  return [el('header', { class: 'band mini-band' }, el('h1', {}, live.name), el('button', { class: 'link light', onclick: () => setCompact(false) }, 'Full window')), sheet];
}
// how to find a value again next run: its module, else pointer paths, else the bytes around it
async function whereIs(h) {
  const loc = await call('live_locate', { addr: h.addr }).catch(() => null);
  const sig = loc ? null : await call('live_signature', { addr: h.addr, kind: h.kind }).catch(() => null);
  let paths = null;
  if (!loc) { // heap value: find pointer chains from the game's code to it, which survive a restart
    Object.assign(live, { busy: true, busyText: 'Finding a way to locate it again after a restart…' }); renderLive();
    paths = await call('live_paths', { addr: h.addr }).catch(() => []);
    Object.assign(live, { busy: false, busyText: '' });
  }
  return { module: loc?.module, offset: loc?.offset, sig, paths, label: h.label, kind: h.kind, addr: h.addr, value: h.value, last: h.value, note: '' };
}
async function addEntry(h) {
  const e = live.refind;
  // "Find again" after a restart: the old paths that still lead here are the ones that survive restarts
  const still = e?.paths?.length ? await call('live_paths_still', { paths: e.paths, addr: h.addr }).catch(() => []) : [];
  const w = await whereIs(h);
  if (still.length) w.paths = still;
  if (e) { Object.assign(e, w, { unsure: false }); live.refind = null; }
  else live.entries.push({ name: h.label || `Value ${live.entries.length + 1}`, frozen: false, ...w });
  saveEntries();
  message(still.length ? `Found ${e.name} again. ${plural(still.length, 'path')} to it survived the restart, so next time it is found by itself.`
    : w.module || w.paths?.length ? (e ? `Found ${e.name} again. If it is lost after the next restart too, Find again once more: each time keeps only the paths that still work.` : 'Saved. It will be found again next time you pick this game.')
      : 'Saved for now. No stable path to it was found, so next time it may need Find again.');
  renderLive();
  if (e && live.helper) nextLost();
}
// after a restart: walk through the saved values that were not found, one at a time
const lostEntries = () => live.entries.filter(e => (e.unsure || (!e.addr && e.note)) && !live.skipped.has(e));
function nextLost() {
  const e = lostEntries()[0];
  if (e) return findAgain(e);
  const left = live.skipped.size;
  Object.assign(live, { helper: false, skipped: new Set() });
  newScan();
  message(left ? `Done. ${plural(left, 'value')} skipped; Find again is next to ${left === 1 ? 'it' : 'each'}.` : 'All your saved values are found again.');
}
function lostPanel() {
  const e = live.refind, lost = lostEntries(), r = live.res;
  const stop = () => { Object.assign(live, { helper: false, skipped: new Set() }); newScan(); };
  if (!e) return lost.length && !r && !live.busy ? el('div', { class: 'tip ask-panel' }, el('b', {}, 'Lost'), el('div', { class: 'ask' },
    el('p', {}, `${plural(lost.length, 'saved value')} could not be found for sure since the game restarted: ${lost.slice(0, 5).map(x => x.name).join(', ')}${lost.length > 5 ? '…' : ''}.`),
    el('button', { class: 'btn primary', onclick: () => { live.helper = true; nextLost(); } }, icon('search'), lost.length === 1 ? 'Help me find it' : 'Find them one by one'))) : null;
  const text = !r ? `Look at ${e.name} in the game, type the number it shows now, then press First scan.`
    : !r.count ? 'Nothing matched. Press New scan, check the number, or pick Any number type.'
      : r.snapshot || r.count > 5 ? `${r.count.toLocaleString()}${r.capped ? '+' : ''} places hold it. Change ${e.name} in the game, type the new number, then press Next scan.`
        : `${plural(r.count, 'match')} left. Press Use for ${e.name} on the right one; if unsure, change it in the game once more and scan again.`.replace('matchs', 'matches');
  return el('div', { class: 'tip ask-panel', role: 'status' }, el('b', {}, live.helper ? `${lost.length} to go` : 'Find again'), el('div', { class: 'ask' }, el('p', {}, text),
    el('div', { class: 'ask-btns' }, live.helper && lost.length > 1 ? el('button', { class: 'btn dark', disabled: live.busy, onclick: () => { live.skipped.add(e); nextLost(); } }, `Skip ${e.name}`) : null,
      el('button', { class: 'btn dark', disabled: live.busy, onclick: stop }, icon('x'), 'Stop'))));
}
// a saved value that could not be relocated: scan for its last known value, the user picks the match
function findAgain(e) {
  newScan();
  const head = e.kind.split(':')[0];
  Object.assign(live, { refind: e, kind: base(e.kind), be: /be$/.test(head), value: e.last ?? '' });
  if (e.label) Object.assign(live, { mode: 'name', value: e.label.split(' (')[0], value2: e.last ?? '' }); // found by name: search by name again, fewer copies
  message(`Look for ${e.name} as usual (its last value was ${e.last ?? 'unknown'}), then press Use for ${e.name} on the right match.`);
  renderLive();
  q('#liveValue')?.focus();
}
// the user checked an unsure entry's number in the game: trust it, and put back its lock
async function confirmEntry(e) {
  Object.assign(e, { unsure: false, last: e.value ?? e.last });
  if (e.frozen) { if (e.lockValue != null) await call('live_write', { addr: e.addr, kind: e.kind, value: e.lockValue }).catch(() => {}); await call('live_freeze', { addr: e.addr, kind: e.kind, on: true }).catch(() => {}); }
  if (e.min || e.max) await setRange(e, e.min, e.max).catch(() => {});
  saveEntries();
  renderLive();
}
async function resolveEntries() {
  for (const e of live.entries) {
    try {
      const r = await call('live_resolve', { module: e.module ?? null, offset: e.offset ?? null, sig: e.sig ?? null, paths: e.paths ?? null, kind: e.kind, last: e.last ?? null });
      Object.assign(e, { addr: r.addr, unsure: !r.sure, note: '' });
      if (e.unsure && e.label && e.last != null) { // found by name: the one place with that name and value is it
        const a = await call('live_by_name', { name: e.label.split(' (')[0], kind: e.kind, value: e.last }).catch(() => []); // label: name (Unreal object)
        if (a.length === 1) Object.assign(e, { addr: a[0], unsure: false });
      }
      if ((e.min || e.max) && !e.unsure) await setRange(e, e.min, e.max);
      if (e.frozen && !e.unsure) { if (e.lockValue != null) await call('live_write', { addr: e.addr, kind: e.kind, value: e.lockValue }); await call('live_freeze', { addr: e.addr, kind: e.kind, on: true }); }
    } catch (x) { e.addr = null; e.note = String(x); }
  }
  renderLive();
}

async function attach(p) {
  let info;
  try { info = await call('live_attach', { pid: p.pid }); } catch (e) { live.err = String(e); return renderLive(); }
  Object.assign(live, { pid: p.pid, name: p.title || p.name, exe: info.exe || p.name, bits: info.bits, res: null, err: '', near: null, tags: null, verdict: {} });
  live.entries = loadEntries();
  live.presets = loadPresets();
  live.keyCount = -1; setKeys();
  renderLive();
  q('#liveValue')?.focus();
  clearInterval(live.timer);
  live.timer = setInterval(liveTick, 1000);
  if (live.entries.length) resolveEntries();
}
const autoSkip = new Set(); // a game you left stays left until it restarts
const hasSaved = p => { try { return JSON.parse(localStorage.getItem('live-entries:' + (p.exe || p.name).toLowerCase()) || '[]').length > 0; } catch { return false; } };
setInterval(async () => {
  if (!platform.desktop || view !== 'live' || live.pid || live.busy || !store.get('auto-attach', false)) return;
  const procs = await call('live_processes', { all: live.all }).catch(() => null);
  if (!procs || view !== 'live' || live.pid) return;
  live.procs = procs;
  const p = procs.find(p => !autoSkip.has(p.pid) && hasSaved(p));
  if (p) { autoSkip.add(p.pid); message(`${p.title || p.name} started: picked it, with its saved values.`); attach(p); }
}, 3000);
async function detach() {
  if (live.pid) autoSkip.add(live.pid);
  live.pick.clear(); live.epick.clear(); live.undo = [];
  clearInterval(live.timer);
  if (live.compact) await setCompact(false);
  await call('live_detach');
  Object.assign(live, { trail: [], pid: null, res: null, err: '', near: null, tags: null, verdict: {}, entries: [], refind: null, helper: false, skipped: new Set(), around: null });
  setKeys();
  loadProcs();
}
async function scan(first) {
  const mode = q('#liveMode').value;
  live.value = q('#liveValue')?.value ?? ''; live.value2 = q('#liveValue2')?.value ?? '';
  if (!NO_VALUE.includes(mode) && !live.value.trim()) { live.err = 'Type the value you see in the game first.'; return renderLive(); }
  const box = (id, was) => q(id) ? q(id).checked : was; // options not shown for this type keep their setting
  if (first) Object.assign(live, { kind: q('#liveKind').value, be: box('#liveBe', live.be), ci: box('#liveCi', live.ci), mapped: box('#liveMapped', live.mapped) });
  Object.assign(live, { mode, busy: true, prog: 0, err: '', verdict: {}, tags: null });
  renderLive();
  const poll = setInterval(async () => { live.prog = await call('live_progress'); const b = q('#liveProg'); if (b) { b.value = live.prog; b.textContent = `${live.prog / 10}%`; } }, 150);
  try { live.res = await call('live_scan', { args: { kind: live.kind, mode, value: live.value, value2: live.value2, first, be: live.be, ci: live.ci, mapped: live.mapped, near: first ? live.near : null } }); }
  catch (e) { live.err = String(e); }
  clearInterval(poll);
  live.busy = false;
  if (live.res && !live.err) { if (first) live.trail = []; (live.trail ||= []).push({ mode, value: NO_VALUE.includes(mode) ? '' : live.value, count: live.res.count, capped: live.res.capped }); }
  if (live.res && (first ? mode === 'name' : ['exact', 'incby', 'decby'].includes(mode))) Object.assign(live, { value: '', value2: '' }); // next scans take a number
  renderLive();
  q('#liveValue')?.select();
}
// Scrambled values (anti-cheat in many games stores money XOR a key): the number never appears as
// typed, but its bytes still change exactly when it changes. Snapshot everything, then narrow by changed / same.
async function guide() {
  newScan();
  Object.assign(live, { guide: true, mode: 'unknown', kind: 'i32' });
  renderLive();
  await scan(true);
}
async function guideStep(mode) {
  live.mode = mode;
  renderLive();
  q('#liveMode').value = mode;
  await scan(false);
}
function newScan() { live.pick.clear(); Object.assign(live, { trail: [], guide: false, refind: null, res: null, err: '', verdict: {}, near: null, mode: 'exact', value: '', value2: '' }); renderLive(); q('#liveValue')?.focus(); }

// ---- telling the real value from copies ----
const sleep = ms => new Promise(r => setTimeout(r, ms));
const readAll = async () => Object.fromEntries((await call('live_read')).hits.map(h => [h.addr, h.value]));
const kindOf = addr => live.res?.hits.find(h => h.addr === addr)?.kind || live.kind;
const put = (addr, value) => call('live_write', { addr, kind: kindOf(addr), value }).catch(() => {});
// a number the game would not show by itself, different from every current match
function testNumber(addr, v, taken) {
  let t = Math.trunc(Number(v) || 0) + 37;
  for (;;) { if (/^[iu]8/.test(kindOf(addr))) t = ((t % 128) + 128) % 128; if (!taken.has(String(t))) return String(t); t++; }
}

// Sets each match to a test number for a moment and watches the game:
// the real value drives its copies (they follow), a display copy gets put back by the game.
async function findReal() {
  const hits = live.res.hits.filter(h => !h.frozen);
  live.busy = true; live.verdict = {}; live.err = '';
  const orig = await readAll(), taken = new Set(Object.values(orig));
  for (const [i, h] of hits.entries()) {
    live.busyText = `Testing match ${i + 1} of ${hits.length}…`; renderLive();
    const t = testNumber(h.addr, orig[h.addr], taken);
    try { await call('live_write', { addr: h.addr, kind: h.kind, value: t }); } catch { live.verdict[h.addr] = { score: -1, note: 'Cannot be changed' }; continue; }
    await sleep(700);
    const now = await readAll();
    const followers = Object.keys(now).filter(a => a !== h.addr && now[a] === t);
    await put(h.addr, orig[h.addr]);
    await sleep(300);
    const after = await readAll();
    for (const a of followers) if (after[a] === t) await put(a, orig[a]);
    live.verdict[h.addr] = now[h.addr] !== t ? { score: 0, note: 'The game puts it back: just a copy' }
      : followers.length ? { score: 3, note: `Most likely the real one: ${followers.length} ${followers.length === 1 ? 'copy' : 'copies'} followed it` }
        : { score: 1, note: 'Kept the test number. Check it in the game' };
  }
  live.busy = false; live.busyText = '';
  message('Test done. Every value is back to what it was.');
  renderLive();
}
// Gives every match its own number at once; the one the game shows identifies the real value.
async function tagAll() {
  const orig = await readAll(), addrs = Object.keys(orig).filter(a => !live.res.hits.find(h => h.addr === a)?.frozen);
  const top = Math.max(...Object.values(orig).map(Number).filter(Number.isFinite), 0);
  let n = addrs.some(a => /^[iu]8/.test(kindOf(a))) ? 51 : (Math.floor(top / 1000) + 2) * 1000 + 1; // e.g. 48920 -> 50001, 50002…
  const taken = new Set(Object.values(orig)), map = {};
  for (const a of addrs) { while (taken.has(String(n))) n++; map[a] = { t: String(n), orig: orig[a] }; await put(a, String(n)); n++; }
  live.tags = map;
  await sleep(500); // a copy the game refreshes from somewhere else loses its test number at once
  const now = await readAll();
  for (const a of addrs) if (now[a] !== map[a].t) live.verdict[a] = { score: 0, note: 'Copy: the game rewrites it' };
  message('Each match now holds its own number. Look at the game.');
  renderLive();
  q('#tagSeen')?.focus();
}
async function untag(keep) {
  const tags = live.tags; live.tags = null;
  for (const [a, x] of Object.entries(tags)) await put(a, x.orig);
  if (keep) { live.res = await call('live_keep', { addrs: [keep] }); live.verdict = {}; message('Found the value the game shows. Change it below.'); }
  else {
    for (const a of Object.keys(tags)) live.verdict[a] ??= { score: 0, note: 'Not the one the game shows' };
    message('Put every value back. None of them is the one the game shows: try Look for the hidden source.');
  }
  renderLive();
}
// every match is a copy: the real value is stored another way (8 bytes, decimal, times 100…)
async function hiddenSource() {
  const r = live.res, copies = new Set(r.hits.map(h => h.addr)), v = r.hits[0]?.value ?? live.value;
  newScan();
  Object.assign(live, { kind: 'any', value: v });
  renderLive();
  await scan(true);
  for (const h of live.res?.hits ?? []) if (copies.has(h.addr)) live.verdict[h.addr] = { score: 0, note: 'Copy found before' };
  message(`Searched every number type and scale for ${v}. Matches stored another way show their type; Find the real one tests them.`);
  renderLive();
}
function nextTo(addr) { Object.assign(live, { near: addr, res: null, verdict: {}, err: '' }); renderLive(); q('#liveValue')?.focus(); }
async function hideCopies() {
  live.res = await call('live_keep', { addrs: live.res.hits.filter(h => (live.verdict[h.addr]?.score ?? 1) > 0).map(h => h.addr) });
  renderLive();
}

// update values in place so typing in a box is not interrupted
function fill(sel, value) { const input = q(sel); if (input && document.activeElement !== input) input.value = value; }
async function liveTick() {
  if (view !== 'live' || live.busy) return;
  if (live.res?.hits.length) {
    try { live.res = await call('live_read'); } catch (e) { if (!/scan is running/.test(e)) { live.err = String(e); clearInterval(live.timer); return renderLive(); } }
    for (const h of live.res.hits) fill(`input[data-addr="${h.addr}"]`, h.value);
  }
  const ok = live.entries.filter(e => e.addr);
  let changed = false;
  if (ok.length) (await call('live_values', { items: ok.map(e => [e.addr, e.kind]) })).forEach((v, i) => { ok[i].value = v; spark(ok[i], v); if (v !== '?' && !ok[i].unsure && ok[i].last !== v) { ok[i].last = v; changed = true; } fill(`input[data-entry="${ok[i].addr}"]`, v); });
  if (changed) saveEntries(); // remembered for Find again
  if (live.around) await aroundTick();
}

function spark(e, v) {
  const n = Number(v);
  if (v === '?' || Number.isNaN(n) || textKind(e.kind)) return;
  (e.hist ||= []).push(n);
  if (e.hist.length > 120) e.hist.shift();
  const box = q(`[data-spark="${e.addr}"]`);
  if (box) box.replaceWith(sparkView(e));
}
function sparkView(e) {
  const h = e.hist || [], lo = Math.min(...h), hi = Math.max(...h), w = 90, ht = 22;
  const box = el('span', { class: 'spark', 'data-spark': e.addr, title: h.length > 1 ? `Last ${h.length} s: ${lo} to ${hi}` : 'History starts now' });
  if (h.length > 1) box.innerHTML = `<svg viewBox="0 0 ${w} ${ht}" width="${w}" height="${ht}" aria-hidden="true"><polyline fill="none" stroke="currentColor" stroke-width="1.5" points="${h.map((y, i) => `${(i / 119 * w).toFixed(1)},${(hi === lo ? ht / 2 : ht - 2 - (y - lo) / (hi - lo) * (ht - 4)).toFixed(1)}`).join(' ')}"/></svg>`;
  return box;
}
function valueBox(addr, kind, value, attr, after) {
  const err = el('div', { class: 'err', hidden: true });
  const input = el('input', { type: 'text', value, [attr]: addr, 'aria-label': `Value at ${addr}`, spellcheck: 'false', inputmode: textKind(kind) ? 'text' : 'decimal' });
  input.onchange = async () => {
    try {
      const want = input.value; // the 1 s refresh may overwrite the box meanwhile
      await keepOld([{ addr, kind }]);
      await call('live_write', { addr, kind, value: want }); err.hidden = true; input.removeAttribute('aria-invalid'); message(`Wrote ${input.value} at ${addr}.`); after?.(input.value);
      await sleep(600); // a display copy is put back by the game at once
      const [now] = await call('live_values', { items: [[addr, kind]] });
      if (attr === 'data-addr' && !textKind(kind) && Number(now) !== Number(want)) {
        live.verdict[addr] = { score: 0, note: 'Copy: the game rewrites it' };
        message(`The game put ${addr} back to ${now}: it only shows a copy. Press Look for the hidden source.`);
        renderLive();
      }
    }
    catch (e) { err.replaceChildren(icon('alert'), String(e)); err.hidden = false; input.setAttribute('aria-invalid', 'true'); }
  };
  return el('div', { class: 'val' }, input, err);
}
function lockBox(addr, kind, on, after) {
  const lock = el('input', { type: 'checkbox', class: 'check', checked: on, 'aria-label': `Lock value at ${addr}`,
    onchange: async () => { try { await call('live_freeze', { addr, kind, on: lock.checked }); after?.(lock.checked); } catch (e) { lock.checked = !lock.checked; message(String(e)); } } });
  return lock;
}
// multi-select: tick rows, then set, lock or unlock them all at once
function pickBox(set, addr) {
  return el('input', { type: 'checkbox', class: 'check', checked: set.has(addr), 'aria-label': `Select ${addr}`, onchange: e => { if (e.target.checked) set.add(addr); else set.delete(addr); renderLive(); } });
}
function pickAll(set, addrs) {
  const all = addrs.length > 0 && addrs.every(a => set.has(a));
  return el('input', { type: 'checkbox', class: 'check', checked: all, 'aria-label': 'Select all', onchange: () => { addrs.forEach(a => all ? set.delete(a) : set.add(a)); renderLive(); } });
}
/** Bar for the ticked rows ({addr, kind, e?}); `extra(input, run)` adds buttons that may read the bar's input. */
function bulkBar(set, rows, extra) {
  if (!rows.length) return null;
  const run = async (what, fn) => {
    let bad = 0;
    for (const [i, r] of rows.entries()) await fn(r, i).catch(() => bad++);
    message(`${what} ${plural(rows.length - bad, 'value')}${bad ? `; ${bad} skipped (not a number, or the address is gone)` : ''}.`);
    if (rows.some(r => r.e)) saveEntries();
    renderLive();
  };
  const v = el('input', { type: 'text', class: 'live-input short', placeholder: 'Value or amount', 'aria-label': 'Value or amount for the selected rows', spellcheck: 'false' });
  const write = async (what, calc) => {
    const cur = await keepOld(rows);
    run(what, async (r, i) => {
      const want = calc(cur[i], r);
      await call('live_write', { addr: r.addr, kind: r.kind, value: want });
      if (r.e?.frozen) r.e.lockValue = want;
    });
  };
  const setAll = () => { const want = v.value.trim(); if (!want) return v.focus(); write(`Set ${want} on`, () => want); };
  // shortcut: Add / Times work on the number shown, so a scaled type (x100) changes by the shown amount
  const math = (what, f) => {
    const d = Number(v.value.trim());
    if (!v.value.trim() || Number.isNaN(d)) return v.focus();
    write(what, (cur, r) => {
      if (textKind(r.kind) || cur == null || cur === '?' || Number.isNaN(Number(cur))) throw Error('not a number');
      const n = f(Number(cur), d);
      return String(/^f/.test(base(r.kind)) ? n : Math.round(n));
    });
  };
  v.onkeydown = e => { if (e.key === 'Enter') setAll(); };
  const lock = on => run(on ? 'Locked' : 'Unlocked', async r => { await call('live_freeze', { addr: r.addr, kind: r.kind, on }); r.frozen = on; if (r.e) { r.e.frozen = on; r.e.lockValue = on ? r.e.value : null; } });
  return el('div', { class: 'live-bar live-bulk', role: 'group', 'aria-label': 'Selected rows' }, el('b', {}, `${rows.length} selected`), v,
    el('button', { class: 'btn primary', onclick: setAll }, icon('check'), 'Set all'),
    el('button', { class: 'btn dark', title: 'Add the amount to each; a minus number takes away', onclick: () => math('Added to', (a, b) => a + b) }, 'Add'),
    el('button', { class: 'btn dark', title: 'Multiply each by the amount', onclick: () => math('Multiplied', (a, b) => a * b) }, 'Times'),
    el('button', { class: 'btn dark', onclick: () => lock(true) }, 'Lock all'),
    el('button', { class: 'btn dark', onclick: () => lock(false) }, 'Unlock all'),
    ...(extra ? extra(v, run) : []),
    el('button', { class: 'link', onclick: () => { set.clear(); renderLive(); } }, 'Clear'));
}
// ---- undo: the values before each change, newest last ----
async function keepOld(items) {
  const old = await call('live_values', { items: items.map(r => [r.addr, r.kind]) }).catch(() => []);
  const batch = items.map((r, i) => ({ addr: r.addr, kind: r.kind, value: old[i] })).filter(x => x.value != null && x.value !== '?');
  if (batch.length) { live.undo.push(batch); live.undo.splice(0, live.undo.length - 30); }
  const b = $('page').querySelector('#liveUndo'); if (b) b.hidden = !live.undo.length;
  return old;
}
async function liveUndo() {
  const b = live.undo.pop();
  if (!b) return;
  let bad = 0;
  for (const x of b) {
    await call('live_write', x).catch(() => bad++);
    const e = live.entries.find(e => e.addr === x.addr && e.frozen);
    if (e) e.lockValue = x.value;
  }
  saveEntries();
  message(`Put back ${plural(b.length - bad, 'value')}${bad ? `; ${bad} could not be written` : ''}.`);
  renderLive();
}
document.addEventListener('keydown', e => {
  if (view === 'live' && live.pid && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'z' && !/^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName)) { e.preventDefault(); liveUndo(); }
});
// "keep at least / at most": the app pulls the value back whenever the game moves it outside
const setRange = (e, min, max) => call('live_range', { addr: e.addr, kind: e.kind, min: min || null, max: max || null });
const pathText = p => `${p.module}${p.module.startsWith('THREADSTACK') ? '-' : '+'}${p.offset} → ${p.offs.length} ${p.offs.length === 1 ? 'jump' : 'jumps'}`;
const opt = (list, cur) => list.map(([k, l]) => el('option', { value: k, selected: k === cur }, l));
const toggle = (id, label, on, title) => el('label', { class: 'live-opt', title }, el('input', { type: 'checkbox', class: 'check', id, checked: on }), label);

function pickerView(sheet) {
  sheet.prepend(tip('Start the game, then pick it here. Single-player games only: online games and anti-cheat can ban accounts for it.'));
  const f = live.filter.toLowerCase();
  const list = (live.procs || []).filter(p => !f || p.name.toLowerCase().includes(f) || p.title.toLowerCase().includes(f) || String(p.pid) === f);
  const find = el('input', { type: 'search', class: 'live-input', placeholder: 'Filter by name or window title', value: live.filter, 'aria-label': 'Filter running programs',
    oninput: () => { live.filter = find.value; renderLive(); const x = q('.live-input'); x.focus(); x.setSelectionRange(x.value.length, x.value.length); } });
  const auto = el('label', { class: 'live-opt', title: 'Only games you saved values for. Their locks come back on too.' }, el('input', { type: 'checkbox', class: 'check', checked: store.get('auto-attach', false), onchange: e => store.set('auto-attach', e.target.checked) }), 'Pick a game with saved values when it starts');
  const all = el('label', { class: 'live-opt' }, el('input', { type: 'checkbox', class: 'check', checked: live.all, onchange: e => { live.all = e.target.checked; loadProcs(); } }), 'Show background programs too');
  sheet.append(el('div', { class: 'live-bar' }, find, el('button', { class: 'btn dark', onclick: loadProcs }, icon('refresh'), 'Refresh'), all, auto));
  if (!live.procs) sheet.append(el('p', { class: 'more' }, 'Looking for running programs…'));
  else if (!list.length) sheet.append(el('div', { class: 'empty' }, el('h2', {}, 'No match'), el('p', {}, live.all ? 'Is the game running? Try part of its name, or Refresh.' : 'Is the game running? Try Show background programs too.')));
  else sheet.append(table(['Program', 'Process', ''], list.slice(0, 400).map(p => el('tr', {},
    el('td', { class: 'name' }, el('div', { class: 'live-proc' }, p.icon ? el('img', { src: p.icon, alt: '', width: 24, height: 24 }) : el('span', { class: 'live-noicon' }),
      el('div', {}, el('div', {}, p.title || p.name), p.title ? el('div', { class: 'live-sub' }, p.name) : null))),
    el('td', { class: 'live-sub' }, `${p.pid}`, p.bits === 32 ? ' · 32-bit' : '', p.children ? ` · +${p.children} helper${p.children === 1 ? '' : 's'}` : ''),
    el('td', { class: 'act' }, el('button', { class: 'link', onclick: () => attach(p) }, 'Pick', icon('right')))))));
  return [band('Live game', [el('span', {}, 'Change values in a running game'), el('span', {}, live.procs ? plural(list.length, 'program') : '')]), sheet];
}

// the scan trail: each scan's count, so you see the matches narrow (48,213 -> 1,204 -> 37 -> 1)
const MODE_TEXT = Object.fromEntries([...FIRST_MODES, ...NEXT_MODES]);
function trailView() {
  if (!(live.trail?.length > 1)) return null; // one scan: the count is already in the title row
  return el('ol', { class: 'trail', 'aria-label': 'Scans so far' }, live.trail.slice(-8).map(t => el('li', {},
    el('span', { class: 'n' }, `${t.count.toLocaleString()}${t.capped ? '+' : ''}`),
    el('span', { class: 'how' }, [MODE_TEXT[t.mode] || t.mode, t.value].filter(Boolean).join(' ')))));
}
function liveView() {
  const sheet = el('div', { class: 'sheet live-sheet' });
  if (live.err) {
    const admin = live.err.startsWith('admin:');
    sheet.append(el('div', { class: 'err live-err', role: 'alert' }, icon('alert'), admin ? live.err.slice(6) : live.err,
      admin ? el('button', { class: 'btn dark', onclick: () => call('live_elevate').catch(e => { live.err = String(e); renderLive(); }) }, 'Restart as administrator') : null));
  }
  if (!live.pid) return pickerView(sheet);
  if (live.compact) return compactView();

  const r = live.res, text = textKind(live.kind);
  if (live.guide && r) {
    const few = !r.snapshot && r.count <= 30;
    sheet.append(el('div', { class: 'tip ask-panel', role: 'status' }, el('b', {}, 'Step'),
      el('div', { class: 'ask' }, el('p', {}, r.count === 0 ? 'Nothing is left. The value may be a decimal or 8 bytes: press New scan, pick that type in Value type, then Unknown starting value.'
        : few ? `${plural(r.count, 'place')} left. Tick Lock on them to keep the value as it is now. Raise it in the game first if you want more. Typing a number here won't work: the game scrambles it.`
          : `${r.count.toLocaleString()}${r.capped ? '+' : ''} places could hold it. Change the value in the game (spend or earn some), then press It changed. Or play a little without changing it and press It stayed the same. Repeat until few are left.`),
        r.count && !few ? el('div', { class: 'ask-btns' },
          el('button', { class: 'btn primary', disabled: live.busy, onclick: () => guideStep('changed') }, icon('refresh'), 'It changed'),
          el('button', { class: 'btn dark', disabled: live.busy, onclick: () => guideStep('unchanged') }, icon('check'), 'It stayed the same')) : null)));
  }
  const lost = lostPanel();
  if (lost) sheet.append(lost);
  else if (!(live.guide && r)) sheet.prepend(tip(!r && live.mode === 'name' ? 'Type what the game might call the value (coins, gold, stars, money) and, if you can see it, its number now. Works best in games made with Lua, JavaScript or Python, or with many named settings.'
    : !r ? 'Type a number you can see in the game, like your gold, and press First scan. No number on screen (a health bar)? Pick Unknown starting value.'
    : r.snapshot ? `Saved ${r.count.toLocaleString()} possible places. Make the value change in the game, then pick Decreased, Increased or Changed and press Next scan.`
      : r.count === 1 && live.verdict[r.hits[0]?.addr]?.score <= 0 ? 'This is only a copy the game shows: it puts the number back. Press Look for the hidden source to search every other way the game may store it.'
      : r.count > 1 ? 'Make the value change in the game (spend some gold, take a hit), then press Next scan with the new value, or with Decreased / Increased. Once only a few are left, More ways › Tag them all shows which one the game uses.'
        : r.count === 1 ? 'Found it. Change the value below, tick Lock to keep it from changing, or Save it to find it again next time.'
          : live.mode === 'name' ? 'Nothing has that name. Try a shorter part of it (coin, gold), or search by the number instead: many games keep names only in their compiled code.'
          : 'Nothing matched. Check the type, or press New scan and try Unknown starting value: some games store a number differently from how they show it (times 10, or scrambled).'));
  const modes = (r ? NEXT_MODES : FIRST_MODES).filter(([m]) => !text || ['exact', 'changed', 'unchanged'].includes(m));
  if (live.mode === 'name' && live.kind === 'any') live.kind = 'i32';
  if (!modes.some(([m]) => m === live.mode)) live.mode = modes[0][0];
  const go = () => scan(!r);
  const keys = e => { if (e.key === 'Enter') { e.preventDefault(); go(); } };
  const mode = el('select', { id: 'liveMode', class: 'live-select', 'aria-label': 'Scan type', disabled: live.busy, onchange: () => { live.value = q('#liveValue')?.value ?? live.value; live.mode = mode.value; renderLive(); } }, opt(modes, live.mode));
  const needs = !NO_VALUE.includes(live.mode);
  const value = needs ? el('input', { id: 'liveValue', type: 'text', class: 'live-input', value: live.value, inputmode: text || live.mode === 'name' ? 'text' : 'decimal', spellcheck: 'false', onkeydown: keys,
    placeholder: live.mode === 'name' ? 'Name, e.g. coins' : live.kind === 'aob' ? 'Bytes, e.g. 64 00 ?? 00' : text ? 'Text, e.g. a hero name' : live.mode === 'between' ? 'From' : ['incby', 'decby'].includes(live.mode) ? 'By how much' : 'Value, e.g. 1500', 'aria-label': 'Value to find' }) : null;
  const value2 = needs && ['between', 'name'].includes(live.mode) ? el('input', { id: 'liveValue2', type: 'text', class: 'live-input short', value: live.value2, inputmode: 'decimal', onkeydown: keys,
    placeholder: live.mode === 'name' ? 'Value now' : 'To', 'aria-label': live.mode === 'name' ? 'Value it has now, optional' : 'Upper value' }) : null;
  const kind = el('select', { id: 'liveKind', class: 'live-select', 'aria-label': 'Value type', disabled: !!r || live.busy, onchange: () => { live.value = q('#liveValue')?.value ?? ''; live.kind = kind.value; renderLive(); } }, opt(LIVE_KINDS, live.kind));
  const helpers = live.busy ? [] : [
    r && !r.snapshot && r.count > 1 && r.count <= 200 && !live.tags && !text && !live.guide ? ['Find the real one', findReal, 'Briefly sets each match to a test number to see which one the game really uses'] : null,
    r && !r.snapshot && r.count > 1 && r.count <= 50 && !live.tags && !text && !live.guide ? ['Tag them all', tagAll, 'Give every match its own number, then type the one the game shows'] : null,
    r && r.count === 1 && !live.near ? ['Find a value next to it', () => nextTo(r.hits[0].addr)] : null,
    Object.keys(live.verdict).length ? ['Hide copies', hideCopies] : null,
    r && r.count && !live.tags && live.kind !== 'any' && r.hits.every(h => (live.verdict[h.addr]?.score ?? 1) <= 0) ? ['Look for the hidden source', hiddenSource, 'Every match is a copy. Search all number types and scales for the value the copies show'] : null,
    !r || (r.count === 0 && !live.guide) ? ['Find a scrambled value', guide, 'Some games scramble values: find it by how it changes instead'] : null,
  ];
  sheet.append(el('div', { class: 'live-bar' }, mode, value, value2, kind,
    el('button', { class: 'btn primary', disabled: live.busy, onclick: go }, icon('search'), r ? 'Next scan' : 'First scan'),
    r ? el('button', { class: 'btn ghost', disabled: live.busy || !!live.tags, onclick: () => live.refind ? findAgain(live.refind) : newScan() }, icon('refresh'), 'New scan') : null,
    el('button', { id: 'liveUndo', class: 'btn ghost', hidden: !live.undo.length, title: 'Put back the values from before your last change (Ctrl+Z)', onclick: liveUndo }, icon('undo'), 'Undo change'),
    menu('More ways', helpers)));
  if (!r) sheet.append(el('details', { class: 'live-more' }, el('summary', {}, 'Options'), el('div', { class: 'live-bar live-opts' },
    text ? (live.kind === 'aob' ? null : toggle('liveCi', 'Ignore upper/lower case', live.ci)) : toggle('liveBe', 'Big-endian (consoles, emulators)', live.be, 'Byte order used by PowerPC consoles and some emulators'),
    toggle('liveMapped', 'Include shared memory', live.mapped, 'Also search memory shared with other programs; emulators often keep the game there. Slower.'))));
  if (live.near && !r) sheet.append(el('p', { class: 'more' }, `Searching only next to ${live.near}, where related values (stars, lives, ammo) are often stored. `,
    el('button', { class: 'link', onclick: () => { live.near = null; renderLive(); } }, 'Search everywhere instead')));
  if (live.tags) {
    const seen = el('input', { id: 'tagSeen', type: 'text', class: 'live-input', inputmode: 'numeric', placeholder: 'Number the game shows', 'aria-label': 'Number the game shows now' });
    const pick = () => { const hit = Object.entries(live.tags).find(([, x]) => x.t === seen.value.trim()); if (hit) untag(hit[0]); else { live.err = `None of the matches holds ${seen.value.trim() || 'that'}. Check the game again, or press None of them.`; renderLive(); } };
    seen.onkeydown = e => { if (e.key === 'Enter') pick(); };
    sheet.append(el('div', { class: 'tip ask-panel' }, el('b', {}, 'Look'),
      el('div', { class: 'ask' }, el('p', {}, `Every match now holds its own number (${Object.values(live.tags)[0].t} and up). Look at the game; if it still shows the old value, open another screen and come back. Which number does it show?`),
        el('div', { class: 'ask-btns' }, seen, el('button', { class: 'btn primary', onclick: pick }, icon('check'), 'That’s the one'), el('button', { class: 'btn dark', onclick: () => untag(null) }, 'None of them')))));
  }
  if (live.busy && !live.busyText) sheet.append(el('div', { class: 'live-bar', role: 'status' },
    el('progress', { id: 'liveProg', class: 'live-prog', max: 1000, value: live.prog, 'aria-label': 'Scan progress' }, `${live.prog / 10}%`),
    el('span', { class: 'more' }, r ? 'Checking the matches…' : 'Searching the game’s memory…'),
    el('button', { class: 'btn dark', onclick: () => call('live_cancel') }, icon('x'), 'Cancel')));
  else if (live.busy) sheet.append(el('p', { class: 'more', role: 'status' }, live.busyText));
  else if (r && r.hits.length) {
    const any = new Set(r.hits.map(h => base(h.kind) + scaleOf(h.kind))).size > 1 || live.kind === 'any';
    const picked = r.hits.filter(h => live.pick.has(h.addr));
    sheet.append(bulkBar(live.pick, picked, live.refind ? null : () => [el('button', { class: 'btn dark', onclick: async () => {
      for (const h of picked) if (!live.entries.some(e => e.addr === h.addr)) await addEntry(h).catch(() => {});
      live.pick.clear(); renderLive();
    } }, icon('download'), 'Save all')]) || '');
    const judged = Object.keys(live.verdict).length || live.tags || r.count === 1;
    sheet.append(table([pickAll(live.pick, r.hits.map(h => h.addr)), r.hits.some(h => h.label) ? 'Name' : 'Address', any ? 'Type' : null, 'Value', 'Lock', '', judged ? 'Is it the one?' : null].filter(x => x !== null), [...r.hits].sort((a, b) => (live.verdict[b.addr]?.score ?? 0.5) - (live.verdict[a.addr]?.score ?? 0.5)).map(h => {
      const v = live.verdict[h.addr], tag = live.tags?.[h.addr];
      const test = el('div', { class: 'ask' }, tag ? el('span', { class: 'verdict best' }, `Tagged ${tag.t}`) : null,
        v ? el('span', { class: v.score >= 3 ? 'verdict best' : v.score <= 0 ? 'verdict no' : 'verdict' }, v.note) : null,
        r.count === 1 && !(v?.score <= 0) ? el('span', { class: 'verdict best' }, 'This is the one') : null);
      const saved = live.entries.some(e => e.addr === h.addr);
      return el('tr', { class: live.pick.has(h.addr) ? 'picked' : null }, el('td', { class: 'pick' }, pickBox(live.pick, h.addr)), el('td', { class: 'name mono' }, h.label ? el('div', {}, el('div', {}, h.label), el('div', { class: 'live-sub' }, h.addr)) : h.addr), any ? el('td', { class: 'live-sub' }, `${SHORT[base(h.kind)]} ${scaleOf(h.kind)}`.trim()) : null,
        el('td', {}, valueBox(h.addr, h.kind, h.value, 'data-addr')), el('td', {}, lockBox(h.addr, h.kind, h.frozen)),
        el('td', { class: 'act' }, live.refind ? el('button', { class: 'link', onclick: () => addEntry(h) }, `Use for ${live.refind.name}`)
          : el('button', { class: 'link', disabled: saved, onclick: () => addEntry(h) }, saved ? 'Saved' : 'Save'),
          r.count <= 5 ? el('button', { class: 'link', title: 'Show the values stored next to it', onclick: () => lookAround(h.addr, h.kind, h.label || h.addr) }, 'Around') : null), judged ? el('td', {}, test) : null);
    })));
  }
  if (r && !r.snapshot && r.count > r.hits.length) sheet.append(el('p', { class: 'more' }, `Showing ${r.hits.length} of ${r.count.toLocaleString()}${r.capped ? '+' : ''}. Narrow it down with Next scan.`));
  if (live.around) sheet.append(...aroundView());
  sheet.append(el('div', { class: 'live-bar live-saved' }, el('h2', { class: 'live-h' }, 'Saved values'),
    live.entries.length ? el('button', { class: 'btn ghost', title: 'A small window that stays over the game', onclick: () => setCompact(true) }, icon('copy'), 'Small window') : null,
    menu('Share', [
      live.entries.length ? ['Copy, to paste in a chat', copyEntries] : null,
      ['Paste values someone copied', pasteEntries],
      live.entries.length ? ['Export to a file', exportEntries] : null,
      ['Import a file or Cheat Engine table', importEntries],
    ], 'download')));
  if (live.presets.length) sheet.append(el('div', { class: 'live-bar presets', role: 'group', 'aria-label': 'Presets' }, el('span', { class: 'more' }, 'Presets'),
    live.presets.map(p => el('span', { class: 'preset' }, el('button', { class: 'btn dark', title: p.items.map(x => `${x.name} ${x.value}${x.frozen ? ' locked' : ''}`).join(', '), onclick: () => applyPreset(p) }, icon('zap'), p.name),
      el('button', { class: 'link', 'aria-label': `Delete preset ${p.name}`, onclick: () => { live.presets = live.presets.filter(x => x !== p); savePresets(); renderLive(); } }, icon('x'))))));
  if (!live.entries.length) sheet.append(el('p', { class: 'more' }, 'Save a value to find it again next time, lock it with Ctrl+Alt+1 to 9 while you play, or import a values file someone shared.'));
  const found = live.entries.filter(e => e.addr), epicked = found.filter(e => live.epick.has(e.addr));
  if (epicked.length) sheet.append(bulkBar(live.epick, epicked.map(e => ({ addr: e.addr, kind: e.kind, e })), (v, run) => {
    const range = which => {
      const want = v.value.trim();
      if (which && (!want || Number.isNaN(Number(want)))) return v.focus();
      run(which === 'min' ? `Keeping at least ${want}:` : which ? `Keeping at most ${want}:` : 'No limits on', async r => {
        const min = which === 'min' ? want : which ? r.e.min : null, max = which === 'max' ? want : which ? r.e.max : null;
        await setRange(r.e, min, max); Object.assign(r.e, { min: min || null, max: max || null });
      });
    };
    return [
      el('button', { class: 'btn dark', title: 'The game can raise it, but it never drops below the amount', onclick: () => range('min') }, 'Keep at least'),
      el('button', { class: 'btn dark', title: 'The game can lower it, but it never goes above the amount', onclick: () => range('max') }, 'Keep at most'),
      epicked.some(e => e.min || e.max) ? el('button', { class: 'btn dark', onclick: () => range(null) }, 'No limits') : null,
      el('button', { class: 'btn dark', title: 'Ctrl+Alt+Shift+its number sets it to the amount while you play; an empty box removes it', onclick: () => {
        const q2 = v.value.trim();
        for (const e of epicked) e.quick = q2 || undefined;
        live.epick.clear(); saveEntries(); message(q2 ? `Ctrl+Alt+Shift+number now sets ${plural(epicked.length, 'value')} to ${q2}.` : 'Hotkey values removed.'); renderLive();
      } }, 'Hotkey value'),
      el('button', { class: 'btn dark', title: 'Remember their values, locks and limits under the name in the box', onclick: () => {
        const name = v.value.trim();
        if (!name) return v.focus();
        live.presets = live.presets.filter(p => p.name !== name).concat({ name, items: epicked.map(e => ({ name: e.name, value: e.value, frozen: !!e.frozen, min: e.min || null, max: e.max || null })) });
        savePresets(); live.epick.clear(); message(`Preset ${name} saved. Press it under Saved values to apply it.`); renderLive();
      } }, 'Save as preset'),
      el('button', { class: 'btn dark', title: 'Put them in a group named by the box; an empty box takes them out', onclick: () => {
        const g = v.value.trim();
        for (const e of epicked) e.group = g || undefined;
        const order = [...new Set(live.entries.map(e => e.group || ''))]; // keep groups together, in the order they first appear
        live.entries = order.flatMap(n => live.entries.filter(e => (e.group || '') === n));
        live.epick.clear(); saveEntries();
        message(g ? `Moved ${plural(epicked.length, 'value')} to ${g}.` : `Took ${plural(epicked.length, 'value')} out of their group.`);
        renderLive();
      } }, 'Group'),
      el('button', { class: 'btn dark', onclick: async () => {
        for (const e of epicked) { if (e.frozen) await call('live_freeze', { addr: e.addr, kind: e.kind, on: false }).catch(() => {}); if (e.min || e.max) await setRange(e).catch(() => {}); }
        live.entries = live.entries.filter(e => !epicked.includes(e)); live.epick.clear(); saveEntries(); renderLive();
      } }, icon('x'), 'Remove')].filter(Boolean);
  }));
  const grouped = live.entries.some(e => e.group), newGroup = i => grouped && (i === 0 || (live.entries[i].group || '') !== (live.entries[i - 1].group || ''));
  if (live.entries.length) sheet.append(table([pickAll(live.epick, found.map(e => e.addr)), 'Name', 'Value', 'Lock', ''], live.entries.flatMap((e, i) => {
    const name = el('input', { type: 'text', value: e.name, 'aria-label': 'Name', spellcheck: 'false', onchange: () => { e.name = name.value; saveEntries(); } });
    return [newGroup(i) ? el('tr', { class: 'grp' }, el('th', { colspan: 5, scope: 'colgroup' }, e.group || 'No group')) : null, el('tr', { class: e.addr && live.epick.has(e.addr) ? 'picked' : null }, el('td', { class: 'pick' }, e.addr ? pickBox(live.epick, e.addr) : null),
      el('td', { class: 'entry-name' }, el('div', { class: 'val' }, name), el('div', { class: 'live-sub entry-where', title: e.module ? 'Same place every run' : e.paths?.length ? `Found through ${plural(e.paths.length, 'pointer path')} from the game’s code` : 'Found again by the bytes around it' },
        el('span', {}, `${SHORT[base(e.kind)]} ${scaleOf(e.kind)}`.trim(), ' · '),
        e.addr ? el('div', { class: 'ask' }, e.module ? `${e.module}+${e.offset}` : e.paths?.length ? pathText(e.paths[0]) : e.addr,
          e.paths?.length > 1 && !e.module ? el('details', { class: 'paths' }, el('summary', {}, `${e.paths.length} paths`),
            el('ol', {}, e.paths.slice(0, 20).map((p, n) => el('li', {}, pathText(p), n ? el('button', { class: 'link', title: 'Lost after a restart? Keep only a path that still works', onclick: () => { e.paths = [p]; saveEntries(); message(`${e.name} now uses only ${pathText(p)}.`); renderLive(); } }, 'Use only this') : el('span', { class: 'live-sub' }, ' (first)'))))) : null)
          : e.note ? el('div', { class: 'ask' }, el('span', {}, e.note), el('button', { class: 'link', onclick: () => findAgain(e) }, 'Find again')) : 'Finding…')),
      el('td', {}, e.addr ? valueBox(e.addr, e.kind, e.value ?? '', 'data-entry', v => { if (e.frozen) { e.lockValue = v; saveEntries(); } }) : null,
        e.addr && !textKind(e.kind) ? sparkView(e) : null,
        e.unsure ? el('p', { class: 'live-note', role: 'note' }, 'Not sure this is it. Does the game show this number? ', el('button', { class: 'link', onclick: () => confirmEntry(e) }, 'Yes, it’s right'), ' or Find again.') : null),
      el('td', {}, e.addr ? el('div', { class: 'ask' }, lockBox(e.addr, e.kind, e.frozen, on => { e.frozen = on; e.lockValue = on ? q(`input[data-entry="${e.addr}"]`)?.value : null; saveEntries(); }),
        keyName(i) ? el('span', { class: 'live-sub', title: 'Locks or unlocks it while you play' }, keyName(i)) : null,
        e.quick != null && live.keys.includes(11 + i) ? el('span', { class: 'live-sub', title: `Ctrl+Alt+Shift+${i + 1} sets it to ${e.quick}` }, `⇧ sets ${e.quick}`) : null,
        e.min ? el('span', { class: 'verdict', title: 'Never drops below this' }, `≥ ${e.min}`) : null,
        e.max ? el('span', { class: 'verdict', title: 'Never goes above this' }, `≤ ${e.max}`) : null) : null),
      el('td', { class: 'act' }, menu('', [
        e.addr ? ['Find again', () => findAgain(e), 'Shows the wrong number? Look for it again; the paths that still work are kept.'] : null,
        e.addr ? ['Values around it', () => lookAround(e.addr, e.kind, e.name)] : null,
        ['Remove', async () => { if (e.addr && e.frozen) await call('live_freeze', { addr: e.addr, kind: e.kind, on: false }).catch(() => {}); if (e.addr && (e.min || e.max)) await setRange(e).catch(() => {}); live.entries.splice(i, 1); saveEntries(); renderLive(); }],
      ])))].filter(Boolean);
  })));
  const meta = [el('span', {}, `Process ${live.pid}${live.bits === 32 ? ' · 32-bit' : ''}`), r ? el('span', {}, `${r.count.toLocaleString()}${r.capped ? '+' : ''} ${r.snapshot ? 'possible places' : r.count === 1 ? 'match' : 'matches'}`) : null,
    el('button', { class: 'link light', onclick: detach }, 'Pick another program')];
  sheet.prepend(...[trailView()].filter(Boolean));
  return [band(live.name, meta), sheet];
}

if (platform.desktop) {
  $('railLive').hidden = false;
  $('railLive').onclick = openLive;
}
