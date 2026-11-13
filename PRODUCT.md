# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Stack

Vanilla HTML/CSS/JS frontend (no framework), shipped as a Tauri v2 desktop app for Windows. Updates are built in: file-level delta updates for the app content, plus Tauri's signed updater for the native shell.

## Users

Both casual players and modders. Casual players want more gold, items or stats in a game they are playing and are not technical. Modders and power users are comfortable with data trees, raw values and file formats. The surface stays simple for the first group and keeps the depth reachable for the second.

## Product Purpose

Open a game save file, find a value (money, items, stats, flags), change it and write the save back so the game still loads it. Success: the edited save loads in the game with the new value and nothing else changed.

## Positioning

Fully offline and local: saves never leave the machine. Binary saves are patched in place, so anything the editor does not understand is kept byte for byte.

## Operating Context

A player alt-tabs from a game, opens the save from the game's save folder, searches for a number they can see on screen, edits it, saves, and reloads in the game. Keeping a backup of the original is part of the routine.

## Capabilities and Constraints

- Formats: JSON, RPG Maker MV/MZ/XP/VX/VX Ace, Ren'Py (.save and persistent), Python pickle, Unity BinaryFormatter, Easy Save 3 (incl. AES), Naninovel, TyranoScript, Twine SugarCube, Unreal GVAS, QSP, Pokémon Gen 3, plus a raw binary value search (Wolf RPG and unknown formats).
- Search by key name and/or value across the whole save.
- Not supported: Ren'Py re-signing, Pokémon party/PC editing, encrypted Wolf RPG saves, UE 5.4+ property tags.
- Round-trip tests live in `test/` (`npm test`).

## Brand Commitments

Working name "Save Editor". No logo or brand assets yet.

## Evidence on Hand

No real-world game saves, testimonials or user data. Do not invent any.

## Product Principles

1. Never corrupt a save: unknown bytes are preserved and edits are validated before they are written.
2. Find the value first: search is the main way in, the tree comes second.
3. Local and private by default.
4. Plain words for players, exact types and offsets for modders.
