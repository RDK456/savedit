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
Memorable moment: the live scan trail, the match count narrowing scan by scan.

## Direction contract

THESIS: A quiet dark working screen read beside a game: flat surfaces, every figure in Windows' own monospace, every selection marked by one 1px blue line. It refuses rainbow categories, stacked toolbars and button walls.

OWN-WORLD: Ground #171719, surface #131217, text #fff, muted #a3a5ab, accent #4a8ad6 (selections only), warning #d9a441 (edits). Archivo for text; Cascadia Mono/Consolas for addresses, counts and hex. Pill buttons, 6px inputs. Light theme keeps the layout with neutral tokens.

SIMPLICITY RULES: one primary button per screen region; actions needed now and then live in a small menu (More ways, Share, the row's ··· menu); options fold under a disclosure; each fact appears once (file name in the top bar, changes as a dot on the rail, theme in the rail).

FIRST VIEWPORT: Icon rail (Saves, This save, Live game, Changes, theme). Top bar: file name, search, Open and Save. Home is one column: recent saves, then saves found on this computer, the format list folded below.
