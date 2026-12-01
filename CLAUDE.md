# CLAUDE.md — RGScan

RGScan prepares scanned photographs for archiving: order, date, name and write metadata, then export renamed copies with the originals untouched. Read `docs/SPECIFICATION.md` and `docs/ROADMAP.md` before starting any work.

## Working rules

- Work only on the current roadmap phase. Don't start the next phase until the maintainer approves the current one.
- Approved behaviour must not change unless the maintainer asks. If a change is needed, say so first, then record it in CHANGELOG.md and update the tests.
- All tests must pass before a phase is presented. Don't skip or weaken a test without explaining why.
- No unrelated changes to layout, filename rules, metadata fields, defaults or folder structure.
- Source scans are read-only: no code path may write, rename, move or delete a file under the scans root. There must be a test for this.
- Never read, change or test against the maintainer's real `settings.json` or their real photo archive folders. Always use a sample scans root (`rgscan-samples`) and an isolated config folder: set `RGSCAN_CONFIG_DIR` to a scratch folder before running RGScan.
- When testing the GUI, screenshots and input must target only RGScan's own window. Never capture the full screen or send real mouse or keyboard input to the desktop.
- Never use `std::fs::rename` onto a destination that may exist. Use the no-replace rename in `rgscan-files`.
  - Exception (approved 2026-11-30): `rgscan_files::own_file::replace_own_file` may atomically replace RGScan's own config, project and log files (write a temporary file, then rename over the old one). It refuses any path outside RGScan's registered own folders and anything under the scans root, and is never used for archive output. It is the only permitted `fs::rename`; CI checks this.
- Only `rgscan-metadata` talks to ExifTool, always with argument lists (never shell strings).
- `rgscan-core` stays free of GUI and direct file I/O.
- Australian English in the UI and docs.
- Commit after each approved milestone. Tag releases `vX.Y.Z`. Commits use the maintainer's GitHub noreply email; keep their name and email out of the repo (copyright "the RGScan authors").

## Reference project

Match RGView (cloned beside this repo as `../RGView`; github.com/Rghezzi69/RGView) for the GUI framework and version, renderer settings (OpenGL proved reliable on the maintainer's PC; wgpu crashed in RGDraw), workspace layout, `dist` profile, packaging (`cargo-packager`, `cargo-about`) and CI workflows.

## Build

```
cargo build --release -p rgscan-app
cargo test --workspace
```

## When presenting a phase

Give a short report: what changed, what was deliberately left unchanged, tests added, known limitations, and the exact steps for the maintainer to test it on Windows.
