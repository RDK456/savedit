// Save-side helpers: comparing two versions, the guided find, pinned fields, shared field names, checks around saving.
const display = v => typeof v === 'boolean' ? (v ? 'on' : 'off') : v === '' ? '(empty)' : String(v);
// every value in a save by its path, to compare two versions of it
function leaves(root, max = 50000) {
  const out = new Map(), seen = new Set();
  (function walk(n, at) {
    for (const [l, h, k] of kidsOf(n)) {
      if (out.size >= max) return;
      const v = h[k], p = at ? `${at} › ${l}` : l;
      if (v !== null && typeof v === 'object' && !v[LEAF]) { if (!seen.has(v)) { seen.add(v); walk(v, p); } }
      else out.set(p, display(isBox(v) ? v.v : v));
    }
  })(root, '');
  return out;
}
// "party › 0 › gold" back to its field: {label, h, k}, or null when this save has no such field
function fieldAt(root, where) {
  for (const [l, h, k] of kidsOf(root)) {
    const v = h[k], group = v !== null && typeof v === 'object' && !v[LEAF];
    if (!group && where === String(l)) return { label: l, h, k };
    if (group && where.startsWith(`${l} › `)) { const r = fieldAt(v, where.slice(String(l).length + 3)); if (r) return r; }
  }
  return null;
}
const numeric = s => s != null && s.trim() !== '' && Number.isFinite(Number(s));
// Which fields went from a to b between two versions of a save? The strictest answer that finds something:
// those exact numbers, then the same step or scale (a counter kept ×100), then every number that changed.
// shortcut: compares the first 500,000 values, raise it if bigger saves turn up
function guideFind(old, now, a, b) {
  if (now.search) { // unknown format: the same place held a, now holds b
    if (!numeric(a) || !numeric(b)) return { how: 'need', rows: [] };
    const was = new Set(old.search(a).map(h => h[0]));
    return { how: 'exact', rows: now.search(b).filter(h => was.has(h[0])).map(([label, h, k]) => ({ label, h, k, where: label })) };
  }
  const A = leaves(old.root, 500000), B = leaves(now.root, 500000);
  const moved = [...B].filter(([p, v]) => numeric(v) && numeric(A.get(p)) && Number(A.get(p)) !== Number(v)).map(([p, v]) => [p, Number(A.get(p)), Number(v)]);
  const x = numeric(a) ? Number(a) : null, y = numeric(b) ? Number(b) : null;
  const tiers = [];
  if (x != null || y != null) tiers.push(['exact', ([, o, n]) => (x == null || o === x) && (y == null || n === y)]);
  if (x != null && y != null) tiers.push(['alike', ([, o, n]) => n - o === y - x || (x && y && o && Math.abs(n / o - y / x) < 1e-9)]);
  tiers.push(['all', () => true]);
  for (const [how, ok] of tiers) {
    const rows = moved.filter(ok).slice(0, 500).map(([where]) => ({ ...fieldAt(now.root, where), where })).filter(r => r.h);
    if (rows.length) return { how, rows };
  }
  return { how: 'none', rows: [] };
}
// field names and pins someone shared: names only, never values
function parseNames(text) {
  const d = JSON.parse(text);
  if (d?.savedit !== 'names' || !d.names || typeof d.names !== 'object') throw Error('these are not field names from Save Editor');
  const ok = s => typeof s === 'string' && s.length > 0 && s.length <= 400;
  return { game: ok(d.game) ? d.game : '', names: Object.fromEntries(Object.entries(d.names).filter(([k, v]) => ok(k) && ok(v)).slice(0, 2000)),
    pins: (Array.isArray(d.pins) ? d.pins : []).filter(ok).slice(0, 100) };
}

// ---- your own names for cryptic fields (p_g -> Gold) and pinned fields: one set per game, shared by all its slots ----
const gameKey = () => (file?.game || file?.name || '').toLowerCase();
const fileNames = () => 'names:' + (file?.name || '').toLowerCase(); // where names were kept before 0.0.9
const names = () => ({ ...store.get(fileNames(), {}), ...store.get('names:' + gameKey(), {}) });
function setNames(n) {
  if (fileNames() !== 'names:' + gameKey()) try { localStorage.removeItem(fileNames()); } catch {}
  store.set('names:' + gameKey(), n);
}
const pins = () => store.get('pins:' + gameKey(), []);
function pinButton(where, label) {
  const on = pins().includes(where);
  return el('button', { class: 'pin', 'aria-pressed': String(on), 'aria-label': `Pin ${label}`, title: on ? 'Unpin' : 'Pin: keep this field at the top for every save of this game',
    onclick: () => { store.set('pins:' + gameKey(), on ? pins().filter(p => p !== where) : [...pins(), where]); refresh(); } }, icon('pin'));
}
function copyNames() {
  const text = JSON.stringify({ savedit: 'names', game: file.game || '', names: names(), pins: pins() });
  navigator.clipboard.writeText(text).then(() => message('Copied the field names and pins, without any values. Paste them in a chat.'), e => message(`Could not copy: ${e.message || e}`));
}
function pasteNames() {
  const box = el('textarea', { class: 'paste-box', rows: 2, 'aria-label': 'Paste shared field names here', placeholder: 'Press Ctrl+V here to add field names someone shared. Esc to cancel.' });
  box.onpaste = e => {
    e.preventDefault();
    try {
      const d = parseNames(e.clipboardData.getData('text')), n = Object.keys(d.names).length;
      setNames({ ...d.names, ...names() }); // your own names win
      store.set('pins:' + gameKey(), [...new Set([...pins(), ...d.pins])]);
      refresh();
      message(`Added ${plural(n, 'field name')} and ${plural(d.pins.length, 'pin')}${d.game && d.game !== file.game ? `, made for ${d.game}` : ''}.`);
    } catch (x) { message(`Could not paste: ${x instanceof SyntaxError ? 'that is not shared field names' : x.message || x}`); box.remove(); }
  };
  box.onkeydown = e => { if (e.key === 'Escape') box.remove(); };
  box.onblur = () => box.remove();
  $('page').querySelector('.sheet').prepend(box);
  box.focus();
}

// ---- guided find: note the number, change it in the game, save there, see which field moved ----
let hunt = null; // {step, a, b, old, fmt, res}
function startGuide() {
  if (!doc) return;
  if (unsaved) return banner('Save or undo your changes first, then start the guided find.');
  edits.clear(); picked.clear(); // already on disk; a clean slate lets the save reload by itself
  const n = $('search').value.trim();
  hunt = { step: 1, a: numeric(n) ? n : '', b: '', old: doc, fmt, res: null };
  $('search').value = ''; view = 'guide'; renderAll();
  $('guideNum')?.focus();
}
function guideLoaded() { // the game wrote the save, or the user opened the new one
  if (fmt !== hunt.fmt) { hunt = null; view = 'page'; return banner('That save is a different kind of file, so the two cannot be compared.'); }
  hunt.step = 3; hunt.res = null; view = 'guide';
}
async function guidePick() {
  const g = hunt, f = await platform.open().catch(e => { banner(`Could not open the file: ${e.message || e}`); });
  if (!f) return;
  await openFile(f);
  if (!doc || !file || file.name !== f.name) return;
  hunt = g; guideLoaded(); renderAll();
}
function guideView() {
  const g = hunt, sheet = el('div', { class: 'sheet' });
  const input = (val, label, go) => el('input', { id: 'guideNum', type: 'text', class: 'live-input', inputmode: 'decimal', value: val, placeholder: 'Number, e.g. 1500', 'aria-label': label, spellcheck: 'false', onkeydown: e => { if (e.key === 'Enter') go(); } });
  const step = (n, ...kids) => sheet.append(el('div', { class: 'tip ask-panel', role: 'status' }, el('b', {}, `Step ${n} of 3`), el('div', { class: 'ask' }, kids)));
  const pick = text => el('button', { class: 'btn dark', onclick: guidePick }, icon('open'), text);
  if (g.step === 1) {
    const next = () => { g.a = $('guideNum').value.trim(); g.step = 2; renderPage(); };
    step(1, el('p', {}, 'What number does the game show now? This save must be from that moment; if not, save in the game first.'),
      el('div', { class: 'ask-btns' }, input(g.a, 'Number the game shows now', next), el('button', { class: 'btn primary', onclick: next }, 'Next', icon('right'))));
  } else if (g.step === 2) {
    const watching = file.path && platform.mtime;
    step(2, el('p', {}, watching ? 'In the game, spend or earn some, then save to the same slot. This page moves on by itself when the file changes.' : 'In the game, spend or earn some, save, then open the new save here.'),
      el('div', { class: 'ask-btns' }, pick(watching ? 'It saved to another file…' : 'Open the new save…')));
  } else {
    const find = () => { g.b = $('guideNum').value.trim(); g.res = guideFind(g.old, doc, g.a, g.b); renderPage(); };
    step(3, el('p', {}, 'Got the new save. What number does the game show now?'),
      el('div', { class: 'ask-btns' }, input(g.b, 'Number the game shows after the change', find), el('button', { class: 'btn primary', onclick: find }, icon('search'), 'Find it')));
    if (g.res) {
      const { how, rows } = g.res;
      sheet.append(el('p', { class: 'more' }, {
        exact: `${plural(rows.length, 'field')} went from ${g.a || 'something else'} to ${g.b || 'another number'}.`,
        alike: `No field holds exactly those numbers, but ${rows.length === 1 ? 'this one' : `these ${rows.length}`} changed by the same amount or scale.`,
        all: `No match for those numbers. These ${plural(rows.length, 'number')} changed between the two saves.`,
        need: 'This format needs both numbers: the one before and the one now.',
        none: 'No number changed between the two saves. Did the game save to another slot, or keep it online?' }[how]));
      if (rows.length) sheet.append(editBar(), table([pickVisible(), 'Field', 'Value', 'Type', ''], rows.map(r => fieldRow(r.label, r.h, r.k, r.where, r.where === r.label ? null : r.where))));
      else if (how === 'none') sheet.append(el('div', { class: 'ask-btns' }, pick('Open another save…'), liveHint()));
    }
  }
  return [band('Guided find', [el('span', {}, `Find a number in ${file.name} by changing it in the game`), el('button', { class: 'link light', onclick: () => { hunt = null; go([]); } }, 'Stop')]), sheet];
}
const liveHint = () => platform.desktop ? el('button', { class: 'btn dark', onclick: () => openLive() }, icon('zap'), 'Try Live game') : null;

// ---- around saving ----
// The new bytes must open again before they replace anything.
async function checkOpens(bytes) {
  let pw = ctx.last; // one try with the password given before, so a wrong one cannot loop
  try { await fmt.open(bytes instanceof Uint8Array ? bytes.slice() : new Uint8Array(bytes), file.name, { ask: async () => { const x = pw ?? null; pw = null; return x; } }); }
  catch (e) { throw Error(`the edited save could not be read back (${e.message || e})`); }
}
// ...and the file on disk must be those bytes; if not, the previous ones go back.
async function checkWritten(path, bytes, before) {
  const now = (await platform.read(path)).bytes;
  if (now.length === bytes.length && now.every((b, i) => b === bytes[i])) return;
  await platform.write(path, before);
  throw Error('the file on disk did not match what was written, so the previous version was put back');
}
async function warnRunning() {
  const f = file, i = await platform.saveInfo?.(f.path).catch(() => null);
  if (i?.running && file === f) banner(`${i.running} is running and may save over your edit. Load this slot from its menu before it saves again, or close it first.`);
}
// Steam Cloud (or the game) put back a version you had replaced: say so, and offer your edit
async function checkReverted() {
  const f = file, mine = await platform.reverted?.(f.path).catch(() => null);
  if (!mine || file !== f) return false;
  const at = await platform.mtime(f.path), key = 'kept-old:' + f.path.toLowerCase();
  if (file !== f || store.get(key, 0) === at) return false;
  bannerWith(`${steamCloud(f.path) ? 'Steam Cloud' : 'Something, often Steam Cloud or the game,'} put the old save back over your edit. Turn off Steam Cloud for this game so it stays.`, 'Put my edit back', async () => {
    try { await platform.write(f.path, (await platform.read(mine)).bytes); versions = null; await reloadFile(); message('Your edit is back. Load this slot in the game.'); }
    catch (e) { banner(`Could not put it back: ${e.message || e}`); }
  });
  onDismiss = () => store.set(key, at);
  return true;
}
