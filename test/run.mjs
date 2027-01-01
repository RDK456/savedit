// Round-trip test: open each fixture with the real format code, edit, save to out/,
// then verify with independent tools (node zlib/crypto here, Python + .NET afterwards).
import vm from 'node:vm';
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import nodeCrypto from 'node:crypto';
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const here = import.meta.dirname, fx = path.join(here, 'fixtures'), out = path.join(here, 'out');
fs.mkdirSync(out, { recursive: true });

const LZ = require('lz-string');
const ctx = vm.createContext({ pako: require('pako'), LZString: LZ, JSZip: require('jszip'), Uint8Array, ArrayBuffer, DataView, TextEncoder, TextDecoder, crypto: globalThis.crypto, atob, btoa, escape, unescape, console });
for (const f of ['core', 'formats/json', 'formats/pickle', 'formats/marshal', 'formats/nrbf', 'formats/gvas', 'formats/misc', 'formats/more'])
  vm.runInContext(fs.readFileSync(path.join(here, '..', 'app', 'js', f + '.js'), 'utf8'), ctx, { filename: f + '.js' });
const g = s => vm.runInContext(s, ctx);
const [FORMATS, kidsOf, isBox] = [g('FORMATS'), g('kidsOf'), g('isBox')];

async function open(name, bytes, ask = async () => null) {
  bytes = new Uint8Array(bytes); // real Uint8Array, not a pooled Buffer view
  let err;
  for (const f of FORMATS.filter(f => { try { return f.test(bytes, name); } catch { return false; } })) {
    try { return [f.id, await f.open(bytes, name, { ask })]; } catch (e) { err = e; }
  }
  throw err || Error('no format matched ' + name);
}
function set(doc, p, v) {
  let holder, key, node = doc.root;
  for (const l of p) {
    const k = kidsOf(node).find(([x]) => x === String(l));
    if (!k) throw Error(`no "${l}" among ${kidsOf(node).map(x => x[0]).join(', ')}`);
    [, holder, key] = k; node = holder[key];
  }
  if (isBox(node)) node.v = v; else holder[key] = v;
}
const results = [];
async function edit(name, bytes, fmt, edits, ask) {
  const [id, doc] = await open(name, bytes, ask);
  assert.equal(id, fmt, `${name} detected as ${id}`);
  const unchanged = Buffer.from(await doc.save());
  if (['pickle', 'renpyp', 'gvas', 'marshal', 'nrbf', 'qsp', 'gen3', 'ini', 'xml', 'msgpack', 'nbt', 'sol'].includes(fmt))
    assert.ok(unchanged.equals(Buffer.from(bytes)) || fmt === 'renpyp', `${name}: unedited save is not byte-identical`);
  for (const [p, v] of edits) set(doc, p, v);
  const res = Buffer.from(await doc.save());
  fs.writeFileSync(path.join(out, name), res);
  results.push(`${name}: ${id}`);
  return res;
}

// ---- JSON family (built and checked here)
const obj = { party: { _gold: 1500 }, name: 'Hero' };
const js = JSON.stringify(obj), edits = [[['party', '_gold'], 99999], [['name'], 'Héros']];
const want = JSON.stringify({ party: { _gold: 99999 }, name: 'Héros' });

let r = await edit('data.json', Buffer.from(JSON.stringify(obj, null, 2)), 'json', edits);
assert.equal(r.toString(), JSON.stringify(JSON.parse(want), null, 2));
r = await edit('file1.rpgsave', Buffer.from(LZ.compressToBase64(js)), 'lz', edits);
assert.equal(LZ.decompressFromBase64(r.toString()), want);
r = await edit('story.save', Buffer.from(LZ.compressToBase64(js)), 'lz', edits);
const mz = s => Buffer.from(Buffer.from(zlib.deflateSync(s)).toString('latin1'), 'utf8');
r = await edit('file1.rmmzsave', mz(js), 'mz', edits);
assert.equal(zlib.inflateSync(Buffer.from(r.toString('utf8'), 'latin1')).toString(), want);
r = await edit('tyrano.sav', Buffer.from(escape(js)), 'tyrano', edits);
assert.equal(unescape(r.toString()), want);
r = await edit('data.dat', Buffer.from(Buffer.from(js).toString('base64')), 'b64', edits);
assert.equal(Buffer.from(r.toString(), 'base64').toString(), want);
r = await edit('GlobalSave.nson', zlib.gzipSync(js), 'zjson', edits);
assert.equal(zlib.gunzipSync(r).toString(), want);
const es3 = (pw, data) => {
  const iv = nodeCrypto.randomBytes(16), key = nodeCrypto.pbkdf2Sync(pw, iv, 100, 16, 'sha1');
  const c = nodeCrypto.createCipheriv('aes-128-cbc', key, iv);
  return Buffer.concat([iv, c.update(data), c.final()]);
};
const unes3 = (pw, b) => { const iv = b.subarray(0, 16), d = nodeCrypto.createDecipheriv('aes-128-cbc', nodeCrypto.pbkdf2Sync(pw, iv, 100, 16, 'sha1'), iv); return Buffer.concat([d.update(b.subarray(16)), d.final()]); };
r = await edit('SaveFile.es3', es3('password', js), 'es3aes', edits);
assert.equal(unes3('password', r).toString(), want);
r = await edit('Custom.es3', es3('hunter2', zlib.gzipSync(js)), 'es3aes', edits, async () => 'hunter2');
assert.equal(zlib.gunzipSync(unes3('hunter2', r)).toString(), want);

// ---- binary formats (verified by python / .NET)
const rd = n => fs.readFileSync(path.join(fx, n));
await edit('1-1-LT1.save', rd('1-1-LT1.save'), 'renpy', [
  [['variables', 'store.money'], 999999], [['variables', 'store.player', 'name'], 'Héros the Great'],
  [['variables', 'store.player', 'big'], 2n ** 70n + 1n], [['variables', 'store.flags', 'seen'], false], [['variables', 'store.speed'], -0.75]]);
for (const n of ['p0.pkl', 'p5.pkl'])
  await edit(n, rd(n), 'pickle', [[['root', 0, 'store.money'], 2 ** 40], [['root', 0, 'store.player', 'name'], 'Zoë'.repeat(100)]]);
await edit('persistent', rd('persistent'), 'renpyp', [[['persistent', 'gold'], 5]]);
await edit('game.sav', rd('game.sav'), 'gvas', [[['Gold'], 77], [['PlayerName'], 'Héroïne'], [['Stats', 'Title'], 'Grand Paladin'], [['Inventory', 1, 'Id'], 'mega ether'], [['Flag'], false]]);
// ---- more.js formats
const reopen = async (name, bytes) => (await open(name, bytes))[1].root;
const pl = [[['gold'], 99999], [['name'], 'Héroïne'], [['music'], false], [['vol'], 0.25], [['items', 1], 'mega shield']];
await edit('prefs.plist', rd('prefs.plist'), 'bplist', pl);
await edit('prefsx.plist', rd('prefsx.plist'), 'xml', pl);
{ // GameMaker / Godot ini
  const ini = '[player]\r\ngold="1500.000000"\r\nname="Hero"\r\n; comment\r\n[settings]\r\nvolume=0.5\r\nfull = true\r\n';
  const res = (await edit('game.ini', Buffer.from(ini), 'ini', [[['player', 'gold'], 77], [['player', 'name'], 'Sir "H"'], [['settings', 'full'], false]])).toString();
  assert.equal(res, '[player]\r\ngold="77.000000"\r\nname="Sir \\"H\\""\r\n; comment\r\n[settings]\r\nvolume=0.5\r\nfull = false\r\n');
}
{ // Unity PlayerPrefs (Android XML)
  const x = '<?xml version=\'1.0\' encoding=\'utf-8\' standalone=\'yes\' ?>\n<map>\n    <int name="gold" value="1500" />\n    <string name="hero">Tom &amp; Jerry</string>\n    <float name="vol" value="0.5" />\n</map>\n';
  const res = (await edit('prefs.xml', Buffer.from(x), 'xml', [[['gold'], 2000000], [['hero'], 'A<B'], [['vol'], 1.5]])).toString();
  assert.equal(res, x.replace('1500', '2000000').replace('Tom &amp; Jerry', 'A&lt;B').replace('"0.5"', '"1.5"'));
}
{ // MessagePack map {gold: 100, name: "Hero", items: [1, -2], ok: true, f: 1.5}
  const mp = Buffer.from('85a4676f6c6464a46e616d65a448657265a56974656d739201fea26f6bc3a166cb3ff8000000000000', 'hex');
  const res = await edit('save.msgpack', mp, 'msgpack', [[['gold'], 70000], [['name'], 'H'.repeat(40)], [['items', 1], -1000], [['ok'], false]]);
  const r2 = await reopen('save.msgpack', res);
  assert.deepEqual([r2.get('gold').v, r2.get('name').v, r2.get('items')[1].v, r2.get('ok').v, r2.get('f').v], [70000, 'H'.repeat(40), -1000, false, 1.5]);
}
{ // NBT: gzip Java level.dat and Bedrock little-endian header
  const nbt = le => {
    const u16 = n => { const b = Buffer.alloc(2); le ? b.writeUInt16LE(n) : b.writeUInt16BE(n); return b; }, i32 = n => { const b = Buffer.alloc(4); le ? b.writeInt32LE(n) : b.writeInt32BE(n); return b; };
    const s = t => Buffer.concat([u16(Buffer.byteLength(t)), Buffer.from(t)]);
    const l = Buffer.alloc(8); le ? l.writeBigInt64LE(123n) : l.writeBigInt64BE(123n);
    return Buffer.concat([Buffer.of(10), s(''), Buffer.of(10), s('Data'), Buffer.of(3), s('Gold'), i32(1500), Buffer.of(8), s('LevelName'), s('World'), Buffer.of(4), s('Time'), l,
      Buffer.of(9), s('Pos'), Buffer.of(6), i32(2), Buffer.alloc(16), Buffer.of(0, 0)]);
  };
  const ed = [[['Data', 'Gold'], 9999], [['Data', 'LevelName'], 'Mon Monde'], [['Data', 'Time'], 456]];
  const j = await edit('level.dat', zlib.gzipSync(nbt(false)), 'nbt', ed);
  const want = Buffer.from(nbt(false).toString('latin1').replace('\x00\x05World', '\x00\x09Mon Monde'), 'latin1');
  want.writeInt32BE(9999, want.indexOf('Gold') + 4); want.writeBigInt64BE(456n, want.indexOf('Time') + 4);
  assert.deepEqual(zlib.gunzipSync(j), want);
  const body = nbt(true), hdr = Buffer.alloc(8); hdr.writeInt32LE(10); hdr.writeInt32LE(body.length, 4);
  const br = await edit('bedrock.dat', Buffer.concat([hdr, body]), 'nbt', ed);
  assert.equal(br.readInt32LE(4), br.length - 8);
  const r2 = await reopen('bedrock.dat', br);
  assert.deepEqual([r2.Data.Gold.v, r2.Data.LevelName.v, r2.Data.Time.v], [9999, 'Mon Monde', 456]);
}
{ // Flash .sol, AMF0 and AMF3
  const be16 = n => { const b = Buffer.alloc(2); b.writeUInt16BE(n); return b; }, be32 = n => { const b = Buffer.alloc(4); b.writeUInt32BE(n); return b; };
  const s0 = t => Buffer.concat([be16(t.length), Buffer.from(t)]), num = n => { const b = Buffer.alloc(9); b.writeDoubleBE(n, 1); return b; };
  const sol = (ver, body) => { const rest = Buffer.concat([Buffer.from('TCSO'), Buffer.of(0, 4, 0, 0, 0, 0), s0('save'), be32(ver), body]); return Buffer.concat([Buffer.of(0, 0xbf), be32(rest.length), rest]); };
  const a0 = sol(0, Buffer.concat([s0('gold'), num(1500), Buffer.of(0), s0('player'), Buffer.of(3), s0('name'), Buffer.of(2), s0('Hero'), s0(''), Buffer.of(9, 0)]));
  const r0 = await edit('game.sol', a0, 'sol', [[['gold'], 99999], [['player', 'name'], 'Sir Hero']]);
  assert.equal(r0.readUInt32BE(2), r0.length - 6);
  let t = await reopen('game.sol', r0); assert.deepEqual([t.gold.v, t.player.name.v], [99999, 'Sir Hero']);
  const a3 = sol(3, Buffer.concat([Buffer.of(9), Buffer.from('gold'), Buffer.of(4, 0x8b, 0x5c, 0), Buffer.of(9), Buffer.from('name'), Buffer.of(6, 9), Buffer.from('Hero'), Buffer.of(0)]));
  const r3 = await edit('game3.sol', a3, 'sol', [[['gold'], 200000], [['name'], 'Héros']]);
  t = await reopen('game3.sol', r3); assert.deepEqual([t.gold.v, t.name.v], [200000, 'Héros']);
}

// UE 5.4 GVAS (complete type name tags), built here
{
  const i32 = n => { const b = Buffer.alloc(4); b.writeInt32LE(n); return b; }, u16 = n => { const b = Buffer.alloc(2); b.writeUInt16LE(n); return b; };
  const fstr = s => Buffer.concat([i32(s.length + 1), Buffer.from(s + '\0', 'latin1')]);
  const t = (n, ...kids) => Buffer.concat([fstr(n), i32(kids.length), ...kids]);
  const tag = (name, type, body, fl = 0) => Buffer.concat([fstr(name), type, i32(body.length), Buffer.of(fl), body]);
  const item = id => Buffer.concat([tag('Id', t('StrProperty'), fstr(id)), fstr('None')]);
  const items = Buffer.concat([i32(2), item('potion'), item('ether')]);
  const g5 = Buffer.concat([Buffer.from('GVAS'), i32(3), i32(522), i32(1012), u16(5), u16(4), u16(4), i32(0), fstr('++UE5+Release-5.4'), i32(3), i32(0), fstr('/Script/G.S'), Buffer.of(0),
    tag('Gold', t('IntProperty'), i32(1500)), tag('Name', t('StrProperty'), fstr('Hero')), tag('Flag', t('BoolProperty'), Buffer.alloc(0), 0x10),
    tag('Detail', t('TextProperty'), Buffer.concat([i32(2), Buffer.of(255), i32(1), fstr('PIT')])),
    tag('Items', t('ArrayProperty', t('StructProperty', t('Item', t('/Script/G')))), items), fstr('None'), i32(0)]);
  const res = await edit('ue54.sav', g5, 'gvas', [[['Gold'], 77], [['Name'], 'Héroïne'], [['Flag'], false], [['Detail'], 'GARAGE'], [['Items', 1, 'Id'], 'mega ether']]);
  const [, d] = await open('ue54.sav', res);
  assert.deepEqual(['Gold', 'Name', 'Flag', 'Detail'].map(k => d.root[k].v), [77, 'Héroïne', false, 'GARAGE']);
  assert.equal(d.root.Items[1].Id.v, 'mega ether');
}
await edit('Save01.rvdata2', rd('Save01.rvdata2'), 'marshal', [[[0, 'gold'], 70000], [[0, 'name'], 'Héros']]);
await edit('pokemon.sav', rd('pokemon.sav'), 'gen3', [[['money'], 999999], [['bag', 'Items', 0, 'quantity'], 99]]);
await edit('qsp.sav', rd('qsp.sav'), 'qsp', [[[3], '2000000']]);
await edit('save.dat', rd('save.dat'), 'nrbf', [
  [['Gold'], 1501], [['PlayerName'], 'Sir Hero the Brave'], [['Speed'], 2.75], [['Flag'], false], [['Big'], 2n ** 50n],
  [['Items', '_items', 1, 'Name'], 'elixir'], [['Items', '_items', 1, 'Count'], 9], [['Shared', 'Name'], 'blade'],
  [['Ints', 2], 42], [['Strs', 2], 'see'], [['Dict', 'KeyValuePairs', 0, 'value'], 8], [['C'], 'y'], [['Dec'], '99.5']]);
fs.copyFileSync(path.join(fx, 'savetest.dll'), path.join(out, 'savetest.dll'));

// raw scanner finds and edits a value
const raw = FORMATS.find(f => f.id === 'raw').open(new Uint8Array([0, 0xdc, 5, 0, 0, 9]), 'x.bin');
const hits = raw.search('1500'); assert.ok(hits.length >= 1); hits[0][1].v.v = 1600;
assert.deepEqual([...await raw.save()].slice(1, 3), [0x40, 6]);

// guided find, pins' paths and shared names
vm.runInContext(fs.readFileSync(path.join(here, '..', 'app', 'js', 'save-tools.js'), 'utf8'), ctx, { filename: 'save-tools.js' });
{
  const [find, at, parse] = [g('guideFind'), g('fieldAt'), g('parseNames')];
  const d = o => ({ root: o });
  const a = d({ gold: 1500, hp: 10, time: 5, p: { 'a › b': 150000, same: 7 } }), b = d({ gold: 1200, hp: 10, time: 9, p: { 'a › b': 120000, same: 7 } });
  const at2 = r => JSON.stringify([r.how, r.rows.map(x => x.where)]);
  assert.equal(at2(find(a, b, '1500', '1200')), '["exact",["gold"]]');
  assert.equal(at2(find(a, b, '15', '12')), '["alike",["gold","p › a › b"]]'); // kept ×100
  assert.equal(at2(find(a, b, '', '')), '["all",["gold","time","p › a › b"]]');
  assert.equal(at2(find(a, a, '1', '2')), '["none",[]]');
  assert.equal(at(b.root, 'p › a › b').k, 'a › b');
  assert.equal(at(b.root, 'p › gone'), null);
  const R = FORMATS.find(f => f.id === 'raw'), o = R.open(new Uint8Array([0, 0xdc, 5, 0, 0, 9, 0xb0, 4, 0, 0]), 'x'), n = R.open(new Uint8Array([0, 0xb0, 4, 0, 0, 9, 0xb0, 4, 0, 0]), 'x');
  const hit = find(o, n, '1500', '1200').rows; assert.ok(hit.length && hit.every(x => x.where.startsWith('0x000001')));
  assert.equal(JSON.stringify(parse('{"savedit":"names","names":{"p_g":"Gold","x":5},"pins":["p_g",3]}')), '{"game":"","names":{"p_g":"Gold"},"pins":["p_g"]}');
  assert.throws(() => parse('{"savedit":1}'));
}

console.log(results.join('\n'));
console.log('node checks: all ok');
