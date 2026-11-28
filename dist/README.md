# Package manifests

Not submitted yet. Update the version, URL and SHA256 for each release first.

- **winget**: copy `winget/manifests/...` into a fork of microsoft/winget-pkgs, run `winget validate` and `winget install --manifest <folder>`, then open a pull request.
- **Scoop**: put `scoop/save-editor.json` in your own bucket repo (e.g. RDK456/scoop-bucket); users run `scoop bucket add rdk456 https://github.com/RDK456/scoop-bucket` then `scoop install save-editor`.
  Untested: Scoop unpacks the NSIS installer with 7-Zip; check that `savedit.exe` lands at the top level.
