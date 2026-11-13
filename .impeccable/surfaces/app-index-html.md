---
version: 1
slug: "app-index-html"
primary_target: "app/index.html"
related_targets: []
---

# Editor surface (app/index.html)

Scope: the single editor window of the Save Editor desktop app (Tauri). Mode: Operate.
Audience and job: casual players and modders open a save, find a value, change it, save it back with a backup.
Constraints: offline; every format in PRODUCT.md; works in the desktop shell and a plain browser.
Memorable moment: chapter thumb-tabs down the right edge that jump between a save's top-level sections, and the red "changed" tab collecting every edit.
Unresolved: update host URL for the built-in updater.

## Direction contract

THESIS: The save reads like the item chapter of an official strategy guide: printed heading bars, striped stat tables and coloured thumb tabs. It refuses the grey code-editor tree with a blue accent.

OWN-WORLD: Warm paper ground #f4f1ea, ink #111 for the top bar and table heads. Section colours come from guide chapter tabs (blue #1f6fd1, green #2a9d4b, amber, violet); guide red #e63027 is reserved for edits and Save. Archivo for text, Archivo Narrow uppercase for heading bars and table heads, tabular figures for values. Square corners and 2px ink borders on inputs. Boxed TIP callouts.

STORY: The player opens a save, sees which chapter (section) holds what, searches the number from the game, changes it, and sees every edit gathered under the red tab before saving with a backup.

FIRST VIEWPORT: Black top bar: file name and format at left, centred search, Open and red Save at right. Left: the structure list as a guide's contents page. Centre: chapter heading bar, a large section title, a striped field table (name, value input, type). Right edge: vertical thumb tabs per top-level section plus a red "Changed" tab. Bottom status line: change count, backup, update state.

FORM: Strategy guide, position 1 on my ordered list (pick card). seed:3152e0985b188e07

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance
