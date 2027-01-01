// bundle:  write app/manifest.json (hashes of the bundled UI) before `tauri build`.
// publish <outDir>: write a signed delta-update feed:
//   <outDir>/content/manifest.json + manifest.sig + files/<sha256>   (content-addressed blobs)
//   <outDir>/shell/latest.json + installer, when a signed shell build exists.
// Host <outDir> as static files at SAVEDIT_UPDATE_URL. Old blobs can stay; clients only fetch what changed.
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const root = path.join(import.meta.dirname, '..'), app = path.join(root, 'app');
const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));
const conf = JSON.parse(fs.readFileSync(path.join(root, 'src-tauri', 'tauri.conf.json'), 'utf8'));
const sha = b => crypto.createHash('sha256').update(b).digest('hex');

function walk(dir, base = dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap(e => {
    const p = path.join(dir, e.name);
    return e.isDirectory() ? walk(p, base) : [path.relative(base, p).split(path.sep).join('/')];
  }).filter(f => f !== 'manifest.json').sort();
}

function manifest() {
  const files = {};
  for (const f of walk(app)) { const b = fs.readFileSync(path.join(app, f)); files[f] = { sha256: sha(b), size: b.length }; }
  return { version: pkg.version, minShell: pkg.minShell, files };
}

const [cmd, outArg] = process.argv.slice(2);
if (cmd === 'bundle') {
  fs.writeFileSync(path.join(app, 'manifest.json'), JSON.stringify(manifest(), null, 1));
  console.log(`app/manifest.json: content ${pkg.version}`);
} else if (cmd === 'publish') {
  const out = path.resolve(outArg || path.join(root, 'release'));
  const m = manifest(), body = Buffer.from(JSON.stringify(m, null, 1));
  const key = crypto.createPrivateKey(fs.readFileSync(path.join(os.homedir(), '.savedit-keys', 'content.key')));
  fs.mkdirSync(path.join(out, 'content', 'files'), { recursive: true });
  for (const [f, { sha256 }] of Object.entries(m.files)) fs.copyFileSync(path.join(app, f), path.join(out, 'content', 'files', sha256));
  fs.writeFileSync(path.join(out, 'content', 'manifest.json'), body);
  fs.writeFileSync(path.join(out, 'content', 'manifest.sig'), crypto.sign(null, body, key).toString('base64'));
  console.log(`content ${m.version}: ${Object.keys(m.files).length} files -> ${out}/content`);

  // shell (native) update for tauri-plugin-updater, if `tauri build` produced a signed installer
  const nsis = path.join(root, 'src-tauri', 'target', 'release', 'bundle', 'nsis');
  const exe = fs.existsSync(nsis) && fs.readdirSync(nsis).find(f => f.endsWith(`_${conf.version}_x64-setup.exe`));
  if (exe && fs.existsSync(path.join(nsis, exe + '.sig'))) {
    fs.mkdirSync(path.join(out, 'shell'), { recursive: true });
    fs.copyFileSync(path.join(nsis, exe), path.join(out, 'shell', exe));
    const base = (process.env.SAVEDIT_UPDATE_URL || '').replace(/\/$/, '');
    if (!base) throw Error('set SAVEDIT_UPDATE_URL first: installed apps cannot update from a link without it');
    fs.writeFileSync(path.join(out, 'shell', 'latest.json'), JSON.stringify({
      version: conf.version, pub_date: new Date().toISOString(),
      platforms: { 'windows-x86_64': { signature: fs.readFileSync(path.join(nsis, exe + '.sig'), 'utf8'), url: `${base}/shell/${encodeURIComponent(exe)}` } },
    }, null, 1));
    console.log(`shell ${conf.version}: ${exe}`);
  }
} else {
  console.error('usage: release.mjs bundle | publish [outDir]');
  process.exit(1);
}
