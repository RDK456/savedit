# Save Editor

Desktop (Tauri) save-game editor. UI lives in `app/`, shell in `src-tauri/`.

## Develop

```bash
npm install
npm run dev
npm test
```

## Release

One-time: `npm run keygen` (content key) and `npx tauri signer generate -w ~/.savedit-keys/shell.key` (shell key).

```bash
export SAVEDIT_UPDATE_URL=https://rdk456.github.io/savedit-updates   # baked into the exe
export TAURI_SIGNING_PRIVATE_KEY=~/.savedit-keys/shell.key TAURI_SIGNING_PRIVATE_KEY_PASSWORD=
npm run build                 # installer in src-tauri/target/release/bundle/nsis
node tools/release.mjs publish release/   # release/ is the RDK456/savedit-updates repo
git -C release add -A && git -C release commit -m "x.y.z" && git -C release push   # Pages serves it
```

## Updates

- UI-only change: bump `version` in package.json, `publish`. Apps fetch only changed files (delta), verified by ed25519 signature + sha256.
- Native change: bump `version` in `src-tauri/tauri.conf.json` and `minShell` in package.json, build, `publish`. Apps install the new shell.
- Embedded `index.html` is rewritten by Tauri at build time, so it is always re-downloaded on a delta update.
