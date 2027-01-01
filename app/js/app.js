// UI: contents list | chapter page (field table), search, changes, save, updates.
const $ = id => document.getElementById(id);
const PAGE = 200;

let file = null, doc = null, fmt = null, unsaved = false;
let chain = [];            // [{label, node}] from the root to the current page
let view = 'start';        // start | page | search | changes | live
let lastPage = null;
const picked = new Map();  // edit id -> {t, get, apply}: rows ticked for a bulk change
const edits = new Map();   // edit id -> {where, orig, get, set, t}

// ---- small DOM helpers (all save data goes in as text, never HTML) ----
function el(tag, props, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (v == null || v === false) continue;
    if (k === 'class') e.className = v;
    else if (k.startsWith('on')) e[k] = v;
    else if (k === 'style') e.style.cssText = v;
    else if (k in e && typeof v !== 'string') e[k] = v;
    else e.setAttribute(k, v);
  }
  for (const c of kids.flat()) if (c != null && c !== false) e.append(c instanceof Node ? c : String(c));
  return e;
}
function icon(name) {
  const s = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  s.setAttribute('class', 'i'); s.setAttribute('aria-hidden', 'true');
  const u = document.createElementNS('http://www.w3.org/2000/svg', 'use');
  u.setAttribute('href', '#i-' + name); s.append(u);
  return s;
}
const isContainer = v => v !== null && typeof v === 'object' && !v[LEAF];
const plural = (n, w) => `${n.toLocaleString()} ${w}${n === 1 ? '' : 's'}`;
const sizeText = n => n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1048576).toFixed(1)} MB`;
const TYPE = { int: 'Whole number', num: 'Number', float: 'Decimal', str: 'Text', bool: 'On / off', hex: 'Bytes (hex)', ro: 'Read-only' };

// theme: follows Windows unless picked here; remembered per computer
const THEMES = ['auto', 'light', 'dark'], THEME_TEXT = { auto: 'Theme: auto', light: 'Theme: light', dark: 'Theme: dark' };
let theme = (() => { try { return localStorage.getItem('theme') || 'auto'; } catch { return 'auto'; } })();
function applyTheme() {
  if (theme === 'auto') delete document.documentElement.dataset.theme; else document.documentElement.dataset.theme = theme;
  $('stTheme').textContent = THEME_TEXT[theme];
}
$('stTheme').onclick = () => { theme = THEMES[(THEMES.indexOf(theme) + 1) % 3]; try { localStorage.setItem('theme', theme); } catch {} applyTheme(); };
applyTheme();

let onDismiss = null; // what closing the current banner means, if anything
function banner(msg) { onDismiss = null; $('bannerText').textContent = msg; $('banner').hidden = !msg; }
function message(msg) { $('stMsg').textContent = msg || ''; }
$('bannerClose').onclick = () => { onDismiss?.(); banner(''); };

// ---- opening ----
for (const f of FORMATS) $('fmt').append(el('option', { value: f.id }, f.label));
const ctx = { last: null, ask: async msg => (ctx.last = prompt(msg)) };

// recently opened saves (desktop: real paths), newest first
const store = { get: (k, d) => { try { return JSON.parse(localStorage.getItem(k)) ?? d; } catch { return d; } }, set: (k, v) => { try { localStorage.setItem(k, JSON.stringify(v)); } catch {} } };
let found = null; // saves found on this computer, looked up once per run
function remember(f) {
  if (!f.path) return;
  store.set('recent', [{ path: f.path, name: f.name, at: Date.now() }, ...store.get('recent', []).filter(r => r.path !== f.path)].slice(0, 8));
}
async function openPath(path) {
  try { openFile(await platform.read(path)); }
  catch (e) { banner(`Could not open ${path}: ${e.message || e}`); store.set('recent', store.get('recent', []).filter(r => r.path !== path)); renderPage(); }
}
const ago = ms => { const m = Math.round((Date.now() - ms) / 60000); return m < 1 ? 'just now' : m < 60 ? `${m} min ago` : m < 1440 ? `${Math.round(m / 60)} h ago` : m < 43200 ? `${Math.round(m / 1440)} days ago` : new Date(ms).toLocaleDateString(); };
const dirOf = p => p.replace(/[\\/][^\\/]*$/, '');

async function openFile(f, err) {
  if (err || !f) { if (err) banner(`Could not open the file: ${err.message || err}`); return; }
  if (unsaved && !confirm('You have unsaved changes. Open another file and lose them?')) return;
  hunt = null; ctx.last = null;
  if (f.path && platform.saveInfo) f.game = (await platform.saveInfo(f.path).catch(() => null))?.game;
  file = f; $('fmt').value = '';
  remember(f);
  if (f.path && platform.mtime) platform.mtime(f.path).then(m => { if (file === f) f.mtime = m; });
  await parseFile('');
  if (f.path && doc && !await checkReverted() && file === f && steamCloud(f.path)) banner('This save is in Steam Cloud’s folder: Steam may put the old one back. In Steam, open the game’s Properties › General and turn off Steam Cloud before you save.');
}

async function parseFile(forced) {
  const bytes = file.bytes, name = file.name;
  const order = forced ? [FORMATS.find(f => f.id === forced)]
    : FORMATS.filter(f => { try { return f.test(bytes, name); } catch { return false; } }).concat(FORMATS.find(f => f.id === 'raw'));
  let error;
  doc = null;
  for (const f of order) {
    try { doc = await f.open(bytes, name, ctx); fmt = f; break; } catch (e) { error = e; }
  }
  edits.clear(); picked.clear(); unsaved = false; chain = []; compare = null; $('search').value = ''; banner('');
  if (!doc) { view = 'start'; banner(`“${name}” could not be read as ${forced ? order[0].label : 'any supported format'}: ${error?.message}`); return renderAll(); }
  view = 'page';
  message(fmt.id === 'raw' ? 'Unknown format: search for a number from the game.' : '');
  renderAll();
}

// ---- saving ----
async function save(asCopy) {
  if (!doc) return;
  try {
    const out = await doc.save(), bytes = out instanceof Uint8Array ? out : new Uint8Array(out);
    await checkOpens(bytes);
    if (asCopy) {
      const r = await platform.saveAs(file, out);
      if (!r) return;
      if (r.path) Object.assign(file, { path: r.path, name: r.name });
      message(r.message);
    } else {
      const said = await platform.save(file, out);
      if (file.path) await checkWritten(file.path, bytes, file.bytes);
      message(said);
    }
    file.bytes = bytes; versions = null;
    if (file.path && platform.mtime) file.mtime = await platform.mtime(file.path); // our own write is not the game's
    unsaved = false; banner('');
    renderStatus();
    if (!asCopy && file.path) warnRunning();
  } catch (e) { banner(`Save failed: ${e.message || e}. The original file was not changed.`); }
}

// ---- the game rewrote the open save: reload it, or ask first when there are changes here ----
function bannerWith(msg, label, fn) { banner(msg); $('bannerText').append(' ', el('button', { class: 'link', onclick: fn }, label)); }
async function watchTick() {
  if (!file?.path || !platform.mtime || file.mtime == null) return;
  const m = await platform.mtime(file.path).catch(() => null);
  if (m == null || m === file.mtime) return;
  file.mtime = m;
  if (!unsaved && await checkReverted()) { const say = [...$('bannerText').childNodes], keep = onDismiss; await reloadFile(); $('bannerText').replaceChildren(...say); $('banner').hidden = false; onDismiss = keep; return; }
  if (edits.size || unsaved) return bannerWith('The game changed this save on disk; your changes here are on the old version.', 'Reload it and drop my changes', reloadFile);
  reloadFile();
}
async function reloadFile() {
  const labels = chain.map(c => c.label), was = view;
  try { file.bytes = (await platform.read(file.path)).bytes; } catch (e) { return banner(`Could not reload: ${e.message || e}`); }
  await parseFile($('fmt').value);
  let node = doc?.root; const c = []; // back to the same group, if it is still there
  for (const l of labels) { const k = node && kidsOf(node).find(([x]) => x === l); if (!k) break; node = k[1][k[2]]; c.push({ label: l, node }); }
  chain = c;
  if (doc && ['changes', 'live', 'start'].includes(was)) view = was;
  if (doc && was === 'guide' && hunt) guideLoaded();
  renderAll();
  message('The game saved this file again, so it was reloaded.');
}
setInterval(watchTick, 2000);

// ---- edits ----
const keys = new WeakMap();
function editId(holder, key, box) {
  if (box) return box;
  if (!keys.has(holder)) keys.set(holder, new Map());
  const m = keys.get(holder);
  if (!m.has(key)) m.set(key, {});
  return m.get(key);
}
function parseValue(cur, t, s) {
  if (t === 'int') {
    if (!/^\s*-?\d+\s*$/.test(s)) throw Error('Use a whole number, like 1500');
    const n = BigInt(s.trim());
    if (cur.min != null && n < BigInt(cur.min)) throw Error(`The lowest allowed is ${cur.min}`);
    if (cur.max != null && n > BigInt(cur.max)) throw Error(`The highest allowed is ${cur.max}`);
    return typeof cur.v === 'bigint' || !Number.isSafeInteger(Number(n)) ? n : Number(n);
  }
  if (t === 'float' || t === 'num') {
    const n = Number(s);
    if (!s.trim() || (Number.isNaN(n) && !/^\s*nan\s*$/i.test(s))) throw Error('Use a number, like 2.5');
    return n;
  }
  if (t === 'hex') { const u = unhex(s); if (cur.len && u.length !== cur.len) throw Error(`Use exactly ${cur.len} bytes, like 0a ff`); return hex(u); }
  if (cur.max != null && [...s].length > cur.max) throw Error(`At most ${cur.max} character${cur.max === 1 ? '' : 's'}`);
  return s;
}

function nameCell(label, where, loc) {
  const alias = names()[where];
  const cell = el('td', { class: 'name' });
  const show = () => cell.replaceChildren(el('button', { class: 'name-btn', title: 'Rename this field (only here, the save keeps its name)', onclick: edit }, alias || label),
    alias ? el('span', { class: 'loc' }, label) : '', loc ? el('span', { class: 'loc' }, loc) : '');
  const edit = () => {
    const input = el('input', { type: 'text', value: alias || '', placeholder: label, 'aria-label': `Your name for ${label}`, spellcheck: 'false' });
    const done = keep => {
      if (keep) { const n = names(); const v = input.value.trim(); if (v && v !== label) n[where] = v; else delete n[where]; setNames(n); refresh(); }
      else show();
    };
    input.onkeydown = e => { if (e.key === 'Enter') done(true); if (e.key === 'Escape') done(false); };
    input.onblur = () => done(true);
    cell.replaceChildren(el('div', { class: 'val' }, input));
    input.focus();
  };
  show();
  return cell;
}

// one field row: name | value editor | type | revert
function fieldRow(label, holder, key, where, loc) {
  const v = holder[key], box = isBox(v) ? v : null;
  const t = box ? box.t : typeof v === 'number' ? 'num' : typeof v === 'boolean' ? 'bool' : v === null ? 'ro' : 'str';
  const get = () => box ? box.v : holder[key];
  const set = x => { if (box) box.v = x; else holder[key] = x; };
  const id = editId(holder, key, box);
  const tr = el('tr');
  const cell = el('td');
  const valWrap = el('div', { class: 'val' });
  const err = el('div', { class: 'err', hidden: true });
  const act = el('td', { class: 'act' });

  const sync = () => {
    const e = edits.get(id);
    tr.classList.toggle('changed', !!e);
    act.replaceChildren(e ? el('button', { class: 'undo', title: `Change back to ${display(e.orig)}`, onclick: () => { revert(id); refresh(); } }, icon('undo'), 'Undo') : '', t === 'ro' || doc.search && /^0x/.test(where) ? '' : pinButton(where, label));
  };
  const commit = nv => {
    const e = edits.get(id), orig = e ? e.orig : get();
    set(nv);
    edits.delete(id); // re-adding moves it last, so Ctrl+Z undoes the newest change
    if (nv !== orig) edits.set(id, { where, orig, get, set, t, label });
    unsaved = true;
    sync(); renderStatus();
  };
  const fail = (input, m) => { tr.classList.add('invalid'); input.setAttribute('aria-invalid', 'true'); err.replaceChildren(icon('alert'), m); err.hidden = false; };
  const ok = input => { tr.classList.remove('invalid'); input.removeAttribute('aria-invalid'); err.hidden = true; };

  let input;
  if (t === 'bool') {
    input = el('input', { type: 'checkbox', class: 'check', checked: !!get(), 'aria-label': label, onchange: () => commit(input.checked) });
  } else if (t === 'ro') {
    input = el('span', { class: 'ro' }, v === null ? 'empty' : String(box.v));
  } else {
    const text = String(get());
    input = text.includes('\n')
      ? el('textarea', { 'aria-label': label, spellcheck: 'false' }, text)
      : el('input', { type: 'text', class: t === 'hex' ? 'hex' : null, value: text, 'aria-label': label, spellcheck: 'false', inputmode: ['int', 'num', 'float'].includes(t) ? 'decimal' : null });
    input.onchange = () => {
      try { const nv = parseValue(box || { v: get() }, t, input.value); ok(input); commit(nv); }
      catch (e) { fail(input, e.message); }
    };
    input.onkeydown = e => { if (e.key === 'Escape') { input.value = String(get()); ok(input); } };
  }
  valWrap.append(input, err);
  cell.append(valWrap);
  const api = { t, get, apply: raw => {
    const nv = t === 'bool' ? /^(on|true|yes|1)$/i.test(raw.trim()) : parseValue(box || { v: get() }, t, raw);
    commit(nv); ok(input);
    if (t === 'bool') input.checked = !!nv; else input.value = String(nv);
  } };
  if (picked.has(id)) picked.set(id, api);
  const pick = t === 'ro' ? null : el('input', { type: 'checkbox', class: 'check', checked: picked.has(id), 'aria-label': `Select ${label}`,
    onchange: () => { if (pick.checked) picked.set(id, api); else picked.delete(id); tr.classList.toggle('picked', pick.checked); editSync(); } });
  tr.classList.toggle('picked', picked.has(id));
  tr.append(el('td', { class: 'pick' }, pick), nameCell(label, where, loc), cell,
    el('td', { class: 'type' }, TYPE[t] || t), act);
  sync();
  return tr;
}
function revert(id) { const e = edits.get(id); if (!e) return; e.set(e.orig); edits.delete(id); unsaved = edits.size > 0 || unsaved; }

// ---- pages ----
function band(title, meta, action) {
  return el('header', { class: 'band' }, el('div', { class: 'title-row' }, el('h1', {}, title), action || null), el('div', { class: 'meta' }, meta));
}
function crumbs() {
  const parts = [el('button', { onclick: () => go([]) }, file.name)];
  chain.slice(0, -1).forEach((c, i) => parts.push(icon('right'), el('button', { onclick: () => go(chain.slice(0, i + 1)) }, c.label)));
  return el('nav', { class: 'crumbs', 'aria-label': 'Location' }, parts);
}
const countText = node => { const n = kidsOf(node).length; return Array.isArray(node) ? `${n.toLocaleString()} ${n === 1 ? 'entry' : 'entries'}` : plural(n, 'field'); };
const kindText = node => (node[LABEL] ? `${node[LABEL]} · ` : '') + countText(node);

function tip(text) { return el('aside', { class: 'tip' }, el('b', {}, 'Tip'), el('p', {}, text)); }

const COLS = { Field: 'c-name', 'Game engine': 'c-name', Game: 'c-name', File: 'c-name', Type: 'c-type', Changed: 'c-type', Opened: 'c-type', '': 'c-act' };
const thead = head => el('thead', {}, el('tr', {}, head.map(h => el('th', { scope: 'col', class: typeof h === 'string' ? COLS[h] : 'c-pick' }, h))));
function table(head, rows) { return el('table', {}, thead(head), el('tbody', {}, rows)); }

// ---- bulk change: tick fields, then set them all, or add to / multiply them ----
function pickVisible() {
  const all = el('input', { type: 'checkbox', class: 'check', 'aria-label': 'Select all shown', onchange: () => {
    for (const b of $('page').querySelectorAll('tbody td.pick input')) if (b.checked !== all.checked) { b.checked = all.checked; b.onchange(); }
  } });
  return all;
}
function editBar() { const bar = el('div', { class: 'live-bar live-bulk edit-bulk', role: 'group', 'aria-label': 'Selected fields' }); editSync(bar); return bar; }
// shortcut: Add / Times on whole numbers above 2^53 lose precision, fine for game values
function editSync(bar = $('page').querySelector('.edit-bulk')) {
  if (!bar) return;
  bar.hidden = !picked.size;
  if (!picked.size) return bar.replaceChildren();
  const v = el('input', { type: 'text', class: 'live-input short', placeholder: 'Value or amount', 'aria-label': 'Value or amount for the selected fields', spellcheck: 'false' });
  const run = (what, calc) => {
    const raw = v.value.trim();
    if (!raw) return v.focus();
    let done = 0, bad = 0;
    for (const r of picked.values()) {
      try { const nv = calc(r, raw); if (nv == null) { bad++; continue; } r.apply(String(nv)); done++; } catch { bad++; }
    }
    message(`${what} ${plural(done, 'field')}${bad ? `; ${bad} skipped (wrong type or out of range)` : ''}.`);
  };
  const num = (r, raw, f) => {
    const d = Number(raw);
    if (!['int', 'num', 'float'].includes(r.t) || Number.isNaN(d)) return null;
    const n = f(Number(r.get()), d);
    return r.t === 'int' ? Math.round(n) : n;
  };
  v.onkeydown = e => { if (e.key === 'Enter') run('Changed', (r, raw) => raw); };
  bar.replaceChildren(el('b', {}, `${picked.size} selected`), v,
    el('button', { class: 'btn primary', onclick: () => run('Changed', (r, raw) => raw) }, icon('check'), 'Set all'),
    el('button', { class: 'btn dark', title: 'Add the amount to each; a minus number takes away', onclick: () => run('Added to', (r, raw) => num(r, raw, (a, b) => a + b)) }, 'Add'),
    el('button', { class: 'btn dark', title: 'Multiply each by the amount', onclick: () => run('Multiplied', (r, raw) => num(r, raw, (a, b) => a * b)) }, 'Times'),
    el('button', { class: 'link', onclick: () => { picked.clear(); for (const b of $('page').querySelectorAll('td.pick input')) b.checked = false; $('page').querySelectorAll('tr.picked').forEach(t => t.classList.remove('picked')); editSync(); } }, 'Clear'));
}

function pageView() {
  const node = chain.length ? chain[chain.length - 1].node : doc.root;
  const title = chain.length ? chain[chain.length - 1].label : file.name;
  const pinned = chain.length ? [] : pins().map(w => ({ where: w, ...fieldAt(doc.root, w) })).filter(p => p.h);
  const kids = kidsOf(node).filter(([l]) => !pinned.some(p => p.where === String(l)));
  const sheet = el('div', { class: 'sheet' });
  if (!chain.length && doc.note) sheet.append(tip(doc.note));
  if (!chain.length && !doc.note) sheet.append(tip('Search for a number you can see in the game, like your gold. Change it, save, then reload the save in the game.'));
  if (pinned.length) sheet.append(el('h2', { class: 'live-h' }, 'Pinned'), el('div', { class: 'pinned' }, table(['', 'Field', 'Value', 'Type', ''], pinned.map(p => fieldRow(p.label, p.h, p.k, p.where, p.where === String(p.label) ? null : p.where)))));
  const tbody = el('tbody');
  let shown = 0;
  const more = el('div', { class: 'pager' });
  const addRows = () => {
    for (const [label, h, k] of kids.slice(shown, shown + PAGE)) {
      const v = h[k];
      tbody.append(isContainer(v)
        ? el('tr', {}, el('td', { class: 'pick' }), el('td', { class: 'name' }, label), el('td', {}, el('button', { class: 'link', onclick: () => go([...chain, { label, node: v }]) }, `Open ${countText(v)}`, icon('right'))),
          el('td', { class: 'type' }, v[LABEL] || (Array.isArray(v) ? 'List' : 'Group')), el('td', { class: 'act' }))
        : fieldRow(label, h, k, [...chain.map(c => c.label), label].join(' › ')));
    }
    shown = Math.min(kids.length, shown + PAGE);
    more.replaceChildren(shown < kids.length ? el('button', { class: 'btn dark', onclick: addRows }, `Show ${Math.min(PAGE, kids.length - shown)} more of ${kids.length.toLocaleString()}`) : '');
  };
  addRows();
  sheet.append(editBar());
  sheet.append(kids.length
    ? el('table', {}, thead([pickVisible(), 'Field', 'Value', 'Type', '']), tbody)
    : el('div', { class: 'empty' }, el('h2', {}, 'Nothing in here'), el('p', {}, 'This group is empty in the save.')), more);
  const tools = chain.length ? null : el('div', { class: 'ask-btns' }, el('button', { class: 'btn ghost', title: 'Find a number by changing it in the game and comparing the two saves', onclick: startGuide }, icon('search'), 'Guided find'),
    menu('Field names', [Object.keys(names()).length || pins().length ? ['Copy names and pins to share', copyNames, 'Only the names, never your values'] : null, ['Paste names someone shared', pasteNames]]));
  return [band(title, [chain.length ? crumbs() : el('span', {}, [file.game, fmt.label].filter(Boolean).join(' · ')), el('span', {}, kindText(node))], tools), sheet];
}

function searchView(q) {
  const terms = q.toLowerCase().split(/\s+/).filter(Boolean);
  const hits = [];
  if (doc.search) hits.push(...doc.search(q).map(([l, h, k]) => ({ label: l, h, k, at: [] })));
  else {
    const seen = new Set(); let budget = 3e6;
    (function walk(n, at) {
      for (const [l, h, k] of kidsOf(n)) {
        if (hits.length >= 500 || --budget < 0) return;
        const v = h[k];
        if (isContainer(v)) { if (!seen.has(v)) { seen.add(v); walk(v, [...at, { label: l, node: v }]); } continue; }
        const val = isBox(v) ? v.v : v, path = [...at.map(a => a.label), l].join(' ');
        if (terms.every(t => `${path} ${val}`.toLowerCase().includes(t))) hits.push({ label: l, h, k, at });
      }
    })(doc.root, []);
  }
  $('hits').textContent = hits.length >= 500 ? '500+ matches' : `${hits.length} ${hits.length === 1 ? 'match' : 'matches'}`;
  const sheet = el('div', { class: 'sheet' });
  if (!hits.length) sheet.append(el('div', { class: 'empty' }, el('h2', {}, `No matches for “${q}”`),
    el('p', {}, 'Check the number on screen, or search part of a name instead, like gold or hp.'),
    el('p', { class: 'more' }, 'Still nothing? Change it in the game and let the guided find compare, or change it while the game runs.'),
    el('div', { class: 'ask-btns' }, el('button', { class: 'btn dark', onclick: startGuide }, icon('search'), 'Guided find'), liveHint())));
  else {
    if (hits.length >= 500) sheet.append(tip('Showing the first 500 matches. Add another word or the exact number to narrow it down.'));
    sheet.append(editBar(), table([pickVisible(), 'Field', 'Value', 'Type', ''], hits.map(x => {
      const row = fieldRow(x.label, x.h, x.k, [...x.at.map(a => a.label), x.label].join(' › '), x.at.map(a => a.label).join(' › ') || null);
      if (x.at.length) {
        const loc = row.querySelector('.loc');
        loc.replaceChildren(el('button', { class: 'link', style: 'font-weight:400;font-size:12.5px', onclick: () => { $('search').value = ''; go(x.at); } }, x.at.map(a => a.label).join(' › ')));
      }
      return row;
    })));
  }
  return [band(`“${q}”`, [el('span', {}, `Search in ${file.name}`), el('span', {}, $('hits').textContent)]), sheet];
}

let compare = null; // {rows, error} against the .bak backup
const compareBak = () => compareWith(() => platform.read(file.path + '.bak'), 'the original');
async function compareOther() {
  const f = await platform.open().catch(e => { compare = { error: `Could not open it: ${e.message || e}` }; renderPage(); });
  if (f) compareWith(async () => f, f.name);
}
async function compareWith(load, name) {
  compare = { busy: true, name }; renderPage();
  try {
    const bak = await load();
    const old = await fmt.open(bak.bytes, file.name, ctx);
    const a = leaves(old.root), b = leaves(doc.root), rows = [];
    for (const [p, v] of b) if (a.get(p) !== v) rows.push([p, a.has(p) ? a.get(p) : '(not there)', v]);
    for (const [p, v] of a) if (!b.has(p)) rows.push([p, v, '(gone)']);
    compare = { rows, name };
  } catch (e) { compare = { name, error: name === 'the original' && /os error 2|not find|No such/i.test(String(e)) ? 'There is no .bak yet: it is made the first time you save this file.' : `Could not read ${name}: ${e.message || e}` }; }
  renderPage();
}
function compareTable() {
  if (compare.busy) return el('p', { class: 'more' }, 'Comparing…');
  if (compare.error) return el('p', { class: 'more' }, compare.error);
  if (!compare.rows.length) return el('p', { class: 'more' }, `Nothing differs from ${compare.name}.`);
  return [el('p', { class: 'more' }, `${plural(compare.rows.length, 'value')} ${compare.rows.length === 1 ? 'differs' : 'differ'} from ${compare.name}.${compare.rows.length > 500 ? ' Showing the first 500.' : ''}`),
    table(['Field', compare.name === 'the original' ? 'Original' : 'Other file', 'Now'], compare.rows.slice(0, 500).map(([p, a, b]) => el('tr', { class: 'changed' },
      el('td', { class: 'name' }, p.split(' › ').pop(), el('span', { class: 'loc' }, p)), el('td', { class: 'was' }, a), el('td', {}, el('strong', {}, b)))))];
}

function changesView() {
  const sheet = el('div', { class: 'sheet' });
  if (doc.note) sheet.append(tip(doc.note));
  if (!edits.size) sheet.append(el('div', { class: 'empty' }, el('h2', {}, 'No changes yet'), el('p', {}, 'Values you change show up here, with a way to undo each one.')));
  else sheet.append(table(['Field', 'Was', 'Now', ''], [...edits].map(([id, e]) => el('tr', { class: 'changed' },
    el('td', { class: 'name' }, e.label, el('span', { class: 'loc' }, e.where)),
    el('td', { class: 'was' }, display(e.orig)), el('td', {}, el('strong', {}, display(e.get()))),
    el('td', { class: 'act' }, el('button', { class: 'undo', onclick: () => { revert(id); refresh(); } }, icon('undo'), 'Undo'))))));
  if (edits.size) sheet.append(el('p', {}, el('button', { class: 'link', onclick: copyChanges }, icon('copy'), 'Copy as a table'), el('span', { class: 'more' }, ' to paste in a spreadsheet or a message.')));
  if (platform.versions && file.path) sheet.append(versionsView());
  sheet.append(el('h2', { class: 'live-h' }, 'Compare'),
    el('p', { class: 'more' }, platform.desktop && file.path ? [el('button', { class: 'link', onclick: compareBak }, 'Compare with the .bak'), ' (the untouched file kept at the first save) or '] : '',
      el('button', { class: 'link', onclick: compareOther }, 'compare with another save'), ', like one from before a level, to see which values it changed.'),
    ...[].concat(compare ? compareTable() : []));
  return [band('Changes', [el('span', {}, plural(edits.size, 'change')), el('span', {}, unsaved ? 'Not saved yet' : 'Saved')]), sheet];
}

// tab-separated, so it pastes as a table in a spreadsheet, and lines up in a chat
function copyChanges() {
  const rows = [['Field', 'Where', 'Was', 'Now'], ...[...edits.values()].map(e => [e.label, e.where, display(e.orig), display(e.get())])];
  navigator.clipboard.writeText(rows.map(r => r.join('\t')).join('\n')).then(() => message(`Copied ${plural(edits.size, 'change')}.`), e => message(`Could not copy: ${e.message || e}`));
}
// each save keeps the version it replaced (the last 20), in Save Editor's own folder
let versions = null;
function versionsView() {
  const box = el('div');
  if (!versions || versions.path !== file.path) {
    versions = { path: file.path, list: null };
    platform.versions(file.path).then(l => { versions.list = l; if (view === 'changes') renderPage(); }, () => { versions.list = []; });
  }
  box.append(el('h2', { class: 'live-h' }, 'Earlier versions'));
  const l = versions.list;
  if (!l) box.append(el('p', { class: 'more' }, 'Looking…'));
  else if (!l.length) box.append(el('p', { class: 'more' }, 'Each time you save, the version it replaces is kept here (the last 20).'));
  else box.append(table(['Saved over', 'Size', ''], l.map(([p, ms, size]) => el('tr', {},
    el('td', { class: 'name' }, new Date(ms).toLocaleString(), el('span', { class: 'loc' }, ago(ms))), el('td', { class: 'type' }, sizeText(size)),
    el('td', { class: 'act' }, el('button', { class: 'link', onclick: () => compareWith(() => platform.read(p), `the version from ${ago(ms)}`) }, 'Compare'),
      el('button', { class: 'link', title: 'Put this version back. The current file is kept as a version too.', onclick: () => restoreVersion(p, ms) }, 'Restore'))))));
  return box;
}
async function restoreVersion(p, ms, sure) {
  if (unsaved && !sure) return bannerWith('Restoring drops your unsaved changes here.', 'Restore anyway', () => { banner(''); restoreVersion(p, ms, true); });
  try {
    const old = await platform.read(p);
    await platform.write(file.path, old.bytes);
    versions = null; edits.clear(); unsaved = false; compare = null;
    await reloadFile();
    message(`Restored the version from ${ago(ms)}. The file it replaced is in Earlier versions.`);
  } catch (e) { banner(`Could not restore: ${e.message || e}`); }
}
// Steam Cloud keeps its own copy and may put it back over an edited save
const steamCloud = path => /[\\/]steam[\\/]userdata[\\/]\d+[\\/]\d+[\\/]remote[\\/]/i.test(path || '');

function startView() {
  const rows = [
    ['RPG Maker MV / MZ', '.rpgsave, .rmmzsave'], ['RPG Maker XP / VX / VX Ace', '.rxdata, .rvdata, .rvdata2'], ["Ren'Py", '.save, persistent'],
    ['Unity', '.dat, .data, .es3'], ['Unreal Engine', '.sav'], ['Naninovel', '.nson'], ['TyranoScript', '.sav'],
    ['Twine SugarCube', '.save'], ['QSP', '.sav'], ['Pokémon Gen 3 (GBA)', '.sav, .srm'], ['Any game: JSON', '.json'], ['Anything else', 'number search'],
  ];
  // what's new, once per version; a first install has nothing to compare with
  const seen = store.get('seen-version', null);
  if (!seen) store.set('seen-version', NOTES.version);
  const news = seen && seen !== NOTES.version ? el('aside', { class: 'tip news', role: 'status' }, el('b', {}, `New in ${NOTES.version}`),
    el('div', { class: 'ask' }, el('ul', {}, NOTES.items.map(t => el('li', {}, t))),
      el('button', { class: 'link', onclick: () => { store.set('seen-version', NOTES.version); renderPage(); } }, 'Got it'))) : null;
  // one question here, "which save do I open?": one column, the saves first, the format list folded away
  return [
    band('Open a save', [el('span', {}, platform.desktop ? 'Pick one below, press Open, or drop a save anywhere in this window.' : 'Press Open, or drop a save anywhere in this window.')]),
    news ? el('div', { class: 'start-news' }, news) : null,
    el('div', { class: 'home' },
      platform.desktop ? startLists() : null,
      el('details', { class: 'formats-note' }, el('summary', {}, 'Which games does it read?'),
        el('dl', {}, rows.flatMap(([a, b]) => [el('dt', {}, a), el('dd', {}, b)])),
        el('p', { class: 'more' }, platform.desktop ? 'Saving keeps the untouched original next to it as a .bak file.' : 'Saving downloads the edited copy; keep the original somewhere safe.'))),
  ];
}
// recent files and the saves found in the usual folders (Unity LocalLow, Unreal SaveGames, Saved Games, Steam Cloud…)
function startLists() {
  const wrap = el('div', { class: 'start-lists' });
  const recent = store.get('recent', []);
  const openBtn = (path, name) => el('button', { class: 'link', 'aria-label': `Open ${name}`, onclick: () => openPath(path) }, 'Open', icon('right'));
  if (recent.length) wrap.append(el('h2', { class: 'live-h' }, 'Recent'), table(['File', 'Folder', 'Opened', ''], recent.map(r => el('tr', {},
    el('td', { class: 'name' }, r.name), el('td', { class: 'live-sub path', title: r.path }, dirOf(r.path)), el('td', { class: 'type' }, ago(r.at)), el('td', { class: 'act' }, openBtn(r.path, r.name))))));
  wrap.append(el('h2', { class: 'live-h' }, 'Saves on this computer'));
  if (!found) {
    wrap.append(el('p', { class: 'more' }, 'Looking in the usual save folders…'));
    platform.findSaves().then(f => { found = f; if (view === 'start' || !doc) renderPage(); }, () => { found = []; });
  } else if (!found.length) wrap.append(el('p', { class: 'more' }, 'No saves in the usual folders. Open one from the game’s own folder, or drop it here.'));
  else {
    const f = el('input', { type: 'search', class: 'live-input', placeholder: 'Filter by game or file', 'aria-label': 'Filter saves' });
    const body = el('tbody'), open = new Set(); // games unfolded to all their saves
    const fill = () => {
      const t = f.value.toLowerCase(), games = new Map();
      for (const x of found) if (!t || x.game.toLowerCase().includes(t) || x.path.toLowerCase().includes(t)) games.set(x.game, [...(games.get(x.game) || []), x]);
      const name = x => x.path.split(/[\\/]/).pop();
      const row = (x, first, more) => el('tr', { class: first ? null : 'sub' },
        el('td', { class: 'name' }, first ? [x.game, el('span', { class: 'loc' }, name(x))] : name(x)), el('td', { class: 'live-sub path', title: x.path }, el('bdi', {}, dirOf(x.path))),
        el('td', { class: 'type' }, `${ago(x.modified * 1000)} · ${sizeText(x.size)}`), el('td', { class: 'act' }, more, openBtn(x.path, name(x))));
      body.replaceChildren(...[...games].slice(0, 100).flatMap(([g, list]) => {
        const more = list.length < 2 ? null : el('button', { class: 'link', 'aria-expanded': String(open.has(g)), 'aria-label': `All ${list.length} saves of ${g}`, onclick: () => { open.has(g) ? open.delete(g) : open.add(g); fill(); } }, open.has(g) ? 'Fewer' : `All ${list.length}`);
        return [row(list[0], true, more), ...(open.has(g) ? list.slice(1).map(x => row(x)) : [])];
      }));
    };
    f.oninput = fill; fill();
    wrap.append(el('div', { class: 'live-bar' }, f, el('span', { class: 'more' }, `${plural(found.length, 'save')} in ${plural(new Set(found.map(x => x.game)).size, 'game')}. Open takes the newest one.`)),
      el('table', {}, thead(['Game', 'Folder', 'Changed', '']), body));
  }
  return wrap;
}

// ---- contents (left) and thumb tabs (right) ----
function tocList(node, at, depth) {
  const ol = el('ol');
  const kids = kidsOf(node).filter(([, h, k]) => isContainer(h[k]));
  for (const [label, h, k] of kids.slice(0, 300)) {
    const v = h[k], here = [...at, { label, node: v }];
    const current = view === 'page' && chain.length === here.length && chain.every((c, i) => c.node === here[i].node && c.label === here[i].label);
    const open = chain.length > here.length && here.every((c, i) => chain[i]?.node === c.node && chain[i]?.label === c.label);
    const hasKids = depth < 6 && kidsOf(v).some(([, hh, kk]) => isContainer(hh[kk]));
    const li = el('li');
    const sub = el('div', { hidden: !open });
    const tw = hasKids ? el('button', { class: 'tw', 'aria-expanded': String(open), 'aria-label': `Show inside ${label}`,
      onclick: e => { e.stopPropagation(); const x = tw.getAttribute('aria-expanded') !== 'true'; tw.setAttribute('aria-expanded', String(x)); if (x && !sub.childElementCount) sub.append(tocList(v, here, depth + 1)); sub.hidden = !x; } }, icon('right')) : el('span', { class: 'tw' });
    if (open) sub.append(tocList(v, here, depth + 1));
    li.append(el('div', { style: 'display:flex' }, tw, el('button', { class: 'item', 'aria-current': current ? 'page' : null, onclick: () => { $('search').value = ''; go(here); } },
      el('span', { class: 'name' }, label), el('span', { class: 'lead' }), el('span', { class: 'count' }, kidsOf(v).length.toLocaleString()))), sub);
    ol.append(li);
  }
  if (kids.length > 300) ol.append(el('li', { class: 'more' }, `${kids.length - 300} more on the page`));
  return ol;
}
function renderToc() {
  const toc = $('toc');
  toc.replaceChildren();
  if (!doc) return toc.append(el('li', { class: 'more' }, 'Open a save to see what is inside.'));
  toc.append(el('li', {}, el('div', { style: 'display:flex' }, el('span', { class: 'tw' }),
    el('button', { class: 'item', 'aria-current': view === 'page' && !chain.length ? 'page' : null, onclick: () => { $('search').value = ''; go([]); } },
      el('span', { class: 'name' }, 'Overview'), el('span', { class: 'lead' }), el('span', { class: 'count' }, kidsOf(doc.root).length.toLocaleString())))));
  toc.append(...tocList(doc.root, [], 0).children);
}
// ---- status ----
function renderStatus() {
  $('stFile').textContent = file ? `${file.name} · ${sizeText(file.bytes.length)}` : 'No file open';
  $('topFile').textContent = file ? file.name : '';
  $('railDoc').disabled = !doc;
  $('railChanges').disabled = !doc;
  $('railChanges').classList.toggle('dirty', !!doc && unsaved);
  $('fmtWrap').hidden = !doc && !file;
  if (doc && !$('fmt').value) $('fmt').title = `Detected: ${fmt.label}`;
  const c = $('stChanges');
  c.textContent = !doc ? '' : unsaved ? `${plural(edits.size, 'change')} not saved` : edits.size ? 'All changes saved' : '';
  c.classList.toggle('dirty', unsaved);
  if (doc && !edits.size && platform.desktop && file.path) c.textContent = 'Compare with original';
  c.disabled = !doc || (!edits.size && !(platform.desktop && file.path));
  c.onclick = () => { compare = null; view = 'changes'; renderPage(); renderToc(); };
  $('save').disabled = !doc || !unsaved;
  $('saveAs').disabled = !doc;
  $('search').disabled = !doc;
}

function renderPage() {
  const page = $('page');
  const q = $('search').value.trim();
  if (doc && q) view = 'search';
  else if (view === 'search') view = 'page';
  if (view !== 'search') $('hits').textContent = '';
  const on = view === 'live' ? 'railLive' : view === 'start' || !doc ? 'railHome' : view === 'changes' ? 'railChanges' : 'railDoc';
  for (const b of document.querySelectorAll('.rail button')) b.setAttribute('aria-current', b.id === on ? 'page' : 'false');
  document.body.classList.toggle('no-doc', !doc);
  page.replaceChildren(...[].concat(view === 'live' ? liveView() : view === 'start' || !doc ? startView() : view === 'search' ? searchView(q) : view === 'guide' && hunt ? guideView() : view === 'changes' ? changesView() : pageView()).filter(Boolean));
}
function renderAll() { renderPage(); renderToc(); renderStatus(); }
// a small menu for actions you need now and then: a <details> that closes after a pick or a click elsewhere
function menu(label, items, ic = 'more') {
  const list = items.filter(Boolean);
  if (!list.length) return null;
  return el('details', { class: 'menu', ontoggle: e => { if (e.target.open) e.target.lastChild.scrollIntoView({ block: 'nearest' }); } }, el('summary', { class: 'btn ghost', 'aria-label': label ? null : 'More actions', title: label ? null : 'More actions' }, icon(ic), label),
    el('div', { class: 'menu-list', role: 'menu' }, list.map(([text, fn, title]) => el('button', { role: 'menuitem', title: title || null, onclick: e => { e.target.closest('details').open = false; fn(); } }, text))));
}
addEventListener('click', e => { for (const d of document.querySelectorAll('details.menu[open]')) if (!d.contains(e.target)) d.open = false; });
addEventListener('keydown', e => { if (e.key === 'Escape') for (const d of document.querySelectorAll('details.menu[open]')) { d.open = false; d.querySelector('summary').focus(); } });
// the icon rail: screens at the top, the theme at the foot
$('railHome').onclick = () => { view = 'start'; $('search').value = ''; renderAll(); };
$('railDoc').onclick = () => { if (doc) { $('search').value = ''; go(chain); } };
$('railChanges').onclick = () => $('stChanges').click();
$('railTheme').onclick = () => $('stTheme').click();
function refresh() { const top = $('page').scrollTop; renderAll(); $('page').scrollTop = top; }
function go(c) { chain = c; view = 'page'; renderAll(); $('page').scrollTop = 0; $('page').focus({ preventScroll: true }); }

// ---- updates (desktop only) ----
async function updates() {
  const u = platform.update, st = $('stUpdate');
  if (!u) return;
  const show = (...kids) => st.replaceChildren(...kids);
  let info;
  try { info = await u.check(); } catch (e) { show(el('span', { title: String(e) }, 'Could not check for updates'), el('button', { onclick: updates }, 'Retry')); return; }
  if (!info.configured || !info.available) return show(el('span', {}, `Version ${info.current}${info.configured ? ' · up to date' : ''}`));
  if (info.needsShell) return show(el('span', {}, `Version ${info.latest} needs a full app update`),
    el('button', { onclick: async () => { show(el('span', {}, 'Downloading the app update…')); try { await u.shell(); } catch (e) { show(el('span', {}, `Update failed: ${e}`)); } } }, 'Install'));
  show(el('span', {}, `Update ${info.latest} · ${plural(info.changedFiles, 'file')}, ${sizeText(info.downloadBytes)}`),
    el('button', { onclick: async () => {
      const stop = await u.onProgress((d, t) => show(el('span', {}, `Downloading ${d} of ${t}…`)));
      try {
        await u.apply(); stop?.();
        show(el('span', {}, `Updated to ${info.latest}`), el('button', { onclick: () => { if (!unsaved || confirm('Restarting loses unsaved changes. Restart anyway?')) location.reload(); } }, 'Restart now'));
      } catch (e) { stop?.(); show(el('span', {}, `Update failed: ${e}`), el('button', { onclick: updates }, 'Retry')); }
    } }, 'Install'));
}

// ---- wiring ----
$('open').onclick = async () => { try { openFile(await platform.open()); } catch (e) { banner(`Could not open the file: ${e.message || e}`); } };
$('save').onclick = () => save(false);
$('saveAs').onclick = () => save(true);
$('fmt').onchange = () => { if (file && (!unsaved || confirm('Read the file again with this format and lose your changes?'))) parseFile($('fmt').value); };
let timer;
$('search').oninput = () => { clearTimeout(timer); timer = setTimeout(() => { renderPage(); renderToc(); }, 220); };
$('findForm').onsubmit = e => { e.preventDefault(); clearTimeout(timer); renderPage(); $('page').querySelector('tbody input, tbody .check')?.focus(); };
$('search').onkeydown = e => { if (e.key === 'Escape') { $('search').value = ''; renderAll(); } };
addEventListener('keydown', e => {
  const mod = e.ctrlKey || e.metaKey;
  if (mod && e.key.toLowerCase() === 'o') { e.preventDefault(); $('open').click(); }
  else if (mod && e.key.toLowerCase() === 's') { e.preventDefault(); if (doc) save(e.shiftKey); }
  else if (mod && e.key.toLowerCase() === 'f' && doc) { e.preventDefault(); $('search').focus(); $('search').select(); }
  else if (mod && e.key.toLowerCase() === 'k') { e.preventDefault(); palette(); }
  else if (mod && e.key.toLowerCase() === 'z' && doc && view !== 'live' && !/^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName)) {
    const id = [...edits.keys()].pop();
    if (id) { e.preventDefault(); const x = edits.get(id); revert(id); refresh(); message(`Undid ${x.label}: back to ${display(x.orig)}.`); }
  }
  else if ((e.key === 'ArrowDown' || e.key === 'ArrowUp') && !mod && !e.altKey && e.target.matches?.('td input:not(textarea)') && !e.target.closest('.palette')) {
    // spreadsheet-like: up and down move to the same box in the next row
    const td = e.target.closest('td'), col = [...td.parentNode.children].indexOf(td);
    let tr = td.parentNode;
    while ((tr = e.key === 'ArrowDown' ? tr.nextElementSibling : tr.previousElementSibling)) {
      const next = tr.children[col]?.querySelector('input');
      if (next) { e.preventDefault(); next.focus(); next.select?.(); break; }
    }
  }
});

// ---- Ctrl+K: jump to anything ----
function palette() {
  if (document.querySelector('.palette')) return;
  const acts = [
    ['Open a save…', 'Ctrl+O', () => $('open').click()],
    platform.desktop ? ['Live game: change values in a running game', '', () => typeof openLive === 'function' && openLive()] : null,
    doc ? ['Changes and compare', '', () => { view = 'changes'; renderAll(); }] : null,
    doc ? ['Guided find: change a number in the game and compare', '', startGuide] : null,
    doc ? ['Save', 'Ctrl+S', () => save(false)] : null,
    doc ? ['Save a copy…', 'Ctrl+Shift+S', () => save(true)] : null,
    ['Switch theme', '', () => $('stTheme').click()],
    ...store.get('recent', []).map(r => [`Open ${r.name}`, dirOf(r.path), () => openPath(r.path)]),
    ...(found || []).slice(0, 40).map(f => [`Open ${f.game}: ${f.path.split(/[\\/]/).pop()}`, ago(f.modified * 1000), () => openPath(f.path)]),
  ].filter(Boolean);
  let sel = 0, list = acts;
  const input = el('input', { type: 'text', 'aria-label': 'Type to find an action or a file', placeholder: 'Type to find an action or a file…', spellcheck: 'false' });
  const ul = el('ul', { role: 'listbox', 'aria-label': 'Actions' });
  const close = () => { box.remove(); };
  const run = a => { close(); a[2](); };
  const draw = () => ul.replaceChildren(...list.slice(0, 50).map((a, i) => el('li', { role: 'option', 'aria-selected': String(i === sel), class: i === sel ? 'on' : null, onclick: () => run(a) }, el('span', {}, a[0]), a[1] ? el('span', { class: 'live-sub' }, el('bdi', {}, a[1])) : null)));
  input.oninput = () => {
    const t = input.value.toLowerCase().split(/\s+/).filter(Boolean);
    list = acts.filter(a => t.every(w => `${a[0]} ${a[1]}`.toLowerCase().includes(w)));
    if (doc && input.value.trim()) list.push([`Search the save for “${input.value.trim()}”`, '', () => { $('search').value = input.value.trim(); renderAll(); }]);
    sel = 0; draw();
  };
  input.onkeydown = e => {
    if (e.key === 'Escape') close();
    else if (e.key === 'ArrowDown') { e.preventDefault(); sel = Math.min(list.length - 1, sel + 1); draw(); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); sel = Math.max(0, sel - 1); draw(); }
    else if (e.key === 'Enter' && list[sel]) { e.preventDefault(); run(list[sel]); }
  };
  const box = el('div', { class: 'palette', role: 'dialog', 'aria-modal': 'true', 'aria-label': 'Jump to', onclick: e => { if (e.target === box) close(); } }, el('div', { class: 'palette-box' }, input, ul));
  document.body.append(box);
  draw(); input.focus();
}

// ---- errors: show the details with a Copy button; nothing is sent anywhere ----
function crashed(err) {
  const text = `Save Editor ${typeof NOTES === 'object' ? NOTES.version : ''}\n${navigator.userAgent}\n${err?.stack || err?.message || err}`;
  bannerWith(`Something went wrong: ${err?.message || err}`, 'Copy report', () => navigator.clipboard.writeText(text).then(() => message('Report copied. Paste it in a GitHub issue or a message; check it first, it may name a file.')));
}
addEventListener('error', e => crashed(e.error || e.message));
addEventListener('unhandledrejection', e => crashed(e.reason));
addEventListener('beforeunload', e => { if (unsaved) e.preventDefault(); });
platform.onDrop(openFile, on => { $('drop').hidden = !on; });

renderAll();
platform.startup().then(p => p && platform.read(p)).then(f => f && openFile(f)).catch(e => banner(`Could not open the file: ${e.message || e}`));
setTimeout(updates, 1500);
