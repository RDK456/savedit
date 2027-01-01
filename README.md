# Save Editor

Edit game saves, or change values in a running single-player game. Free, for Windows 10 and 11.

**[Download](https://github.com/RDK456/savedit-updates/releases/latest)** · [Website](https://rdk456.github.io/savedit-updates/)

![A save open in Save Editor, with Gold pinned and changed](https://rdk456.github.io/savedit-updates/site/editor.png)

## Save files

- Finds saves on your computer, grouped by game: Steam libraries on any drive, game folders, Unity, Unreal, Ren'Py, Godot, itch.
- Guided find: change a number in the game, save there, and see which field moved.
- Pin the fields you use and give cryptic ones your own names. Both cover every slot of a game and can be shared.
- Set, add to or multiply several fields at once.
- Each edit is checked before and after writing. The original stays as a `.bak`, and the last 20 versions can be restored.
- Warns when the game is still running, and offers your edit back if Steam Cloud undoes it.

Reads RPG Maker (XP to MZ), Ren'Py, Unity (BinaryFormatter, Easy Save 3, PlayerPrefs), Unreal GVAS, Naninovel, TyranoScript, Twine SugarCube, QSP, Minecraft NBT, Pokémon Gen 3, Flash, Godot/INI, XML, MessagePack and JSON. Any other file can be searched for a number.

## Live game

![The live game view with a value saved as Gold](https://rdk456.github.io/savedit-updates/site/live.png)

- Scan for a number, change it in the game, scan again until one is left.
- Lock values, keep them above or below a limit, or set them with hotkeys.
- Saved values are found again after a restart; a helper walks you through any that are lost.
- Imports Cheat Engine tables (addresses only, scripts are never run).

Single-player games only. It will not attach to games with known anti-cheat.

## Install with Scoop

```powershell
scoop bucket add rdk456 https://github.com/RDK456/scoop-bucket
scoop install rdk456/save-editor
```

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

## License

[MIT](LICENSE). Bundled: pako, lz-string and JSZip (MIT), and the Archivo font (SIL OFL).
