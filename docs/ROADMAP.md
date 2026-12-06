# RGScan — Roadmap

Each phase must build, pass all tests (including those from earlier phases), and be approved by the maintainer on their Windows 11 PC before the next phase starts. After approval: commit, update CHANGELOG.md, and tag (`v0.1.0` … `v1.0.0`).

There are no features planned after 1.0. Anything new needs a spec change first.

---

## Phase 0 — Foundation → v0.1.0

- Cargo workspace as in SPECIFICATION §14. Licence, README, CHANGELOG, CLAUDE.md.
- Window opens with no console window on Windows. Same GUI framework and renderer settings as RGView.
- App settings file created on first run. First-run dialog to choose the scans root and archive root, with the inside-each-other check.
- Application log (`tracing`, rolling file in the OS data folder).
- ExifTool bundled in `tools/exiftool/`, found at startup, run in `-stay_open` mode. Version shown in the status bar. A missing ExifTool or Perl gives a clear error.
- GitHub Actions: build and test on Windows, Linux and macOS.

**Done when:** the app launches on Windows and shows the ExifTool version, and CI is green on all three platforms.

## Phase 1 — Library and event loading → v0.2.0

- Events list built from the subfolders of the scans root, with status icons (all *new* for now). Scans left directly in the scans root are counted and shown as a warning at the top of the list, never silently missed.
- Open an event: scan files, ignore unsupported files (listed), group into photo items (`_a`/`_b`), natural sort.
- Read existing metadata for the whole folder in one ExifTool call.
- ExifTool commands have a time limit (30 s plus 200 ms per file). If ExifTool hangs, the command fails with a clear message and the `-stay_open` process is restarted.
- Folder-name parsing suggests the event name, date and precision.
- Confirm the FastFoto behaviour in SPECIFICATION §15 with real sample scans and adjust grouping and parsing if needed.

**Done when:** sample FastFoto folders load correctly, in predictable order, with fronts, backs and enhanced copies grouped. No file is modified (checked by test).

## Phase 2 — Review and ordering → v0.3.0

- Thumbnail grid with background generation and an on-disk cache.
- Large preview with front/back/enhanced toggles.
- Reorder (drag and drop, keyboard), exclude/restore, multi-select.
- Rotation by orientation flag (right, left, 180°, reset; selected or all), shown in thumbnails and preview. PNG warning.
- Project file created and auto-saved. Order, exclusions and rotations persist when the event is reopened. Undo/redo.
- Thumbnails on worker threads with a 1 GB cache; the project file is created at the first change; the back is rotated on its own in the large preview (the maintainer's decisions, 2026-12-01).
- Missing files never drop items: they keep their place and choices and come back when the files reappear. Nothing is saved while the scan folder or scans root is unavailable; the changes are saved automatically once it is back, and closing asks first while any are unsaved.

**Done when:** an event of 1,000 photos stays responsive, and all choices survive closing and reopening the app.

## Phase 3 — Dating, naming and preview → v0.4.0

- Event panel: name, precision, start date/time, interval, description, keywords, place, date-accuracy note checkbox.
- Anchors.
- Existing-date decisions (replace / keep / exclude).
- Filename template with tokens, and the archive folder name.
- Preview table and validator. Conflicts block export.
- Settings: default time, interval, template, front-version policy, creator/copyright, file-date options, IPTC-IIM option.
- Dates use jiff's calendar; typed dates accept unpadded input; templates must contain `{seq}` and `{suffix}` and end in `.{ext}`; undo also covers anchors, existing-date decisions, precision, start date/time and interval; keywords and place names used in other events are suggested while typing; suggestions can be chosen with the keyboard; anchors can be removed at any precision; a kept existing date keeps the photo's place in the count, writes no date tags, sets the file dates (with "set file dates" on) and is warned about if it falls outside the event's period (the maintainer's decisions, 2026-12-02 and 2026-12-03).

**Done when:** all date and naming unit tests pass, and the preview matches the spec for every precision. Still nothing is written.

## Phase 4 — Export → v0.5.0

- Export pipeline exactly as in SPECIFICATION §10: free-space check, `exiftool -o` to a temporary file, read back and verify, `ImageDataHash` check, no-replace rename, source unchanged check.
- CSV and JSONL logs. Summary dialog. Open folder.
- Times in the processing logs (CSV/JSONL) are local time with the UTC offset. The app's debug log stays in UTC.
- Resume after interruption. "Changed since export" status. The re-export rule.
- Confirm the `DigitalSourceType` code against the IPTC vocabulary (done 2026-12-03: `print`, "Digitised from a non-transparent medium").
- Check in digiKam (Windows) that dates, titles, descriptions, keywords and place are read correctly. Also check Windows Explorer's Details pane.
- The export writes into `<event folder>.rgscan-incomplete` and renames it to its final name only when every file is verified; the rename and the temporary-file delete retry briefly on sharing violations; each export logs its rename method; decisions 1–6 of the Phase 4 plan (the maintainer's decisions, 2026-12-03).

**Done when:** a real event exports correctly, verification passes, digiKam shows the metadata, and the failure and resume integration tests pass.

## Phase 5 — Splitting and merging events → v0.6.0

FastFoto batches will not always match events, especially for an unsorted collection.

- **Split:** select a range of photo items in an event and move them to a new event (new project file; the source folder is unchanged).
- **Merge:** add another scan folder's items to the current event.
- An event can draw from several source folders. The validator stops a source file being used in two events.
- Events list shows virtual events (split and merged) alongside folders.
- Loose scans (directly in the scans root, shown as a warning since Phase 1) could be split into events.
- Renamed event folders: when a folder with no project is opened, look for an unattached project (one whose source folder no longer exists) with a matching fingerprint, and offer to reconnect it.
- The maintainer's decisions (2026-12-05): one **Move to** operation, to a new event (split) or an existing one, also used to move items back, with **Add photos from…** as a shortcut for moving all of another event's items; both projects are saved together, with recovery after an interruption, and the undo history of both events is cleared after a move; moves are refused while either event is exported with its archive folder there, or has an unfinished export; new scans in a folder go to its home event; loose scans appear as an entry that can only be moved from; a renamed folder is offered for reconnection when at least 90% of its recorded files match and only one project qualifies; a new event copies the fields of the one it was split from; every exported file gets `XMP-dc:Source`, its path relative to the scans root.
- The maintainer's decisions (2026-12-06): a folder whose photos have all moved opens normally; an event made by moving photos that has none left keeps its project file but isn't listed, and in 5e it is never listed among "projects whose folders weren't found" or offered for reconnecting; photos returned by Bring back are not announced as new photos.
- The maintainer's request (2026-12-06): **Bring back to this event** for photos moved out of their home event that no event holds (one confirmed operation; they return at the end), and a ⚠ "N photos in no event" mark on that folder in the events list.

**Done when:** split and merged events export correctly, and no source file can be archived twice.

## Phase 6 — Release → v1.0.0

- Installers and archives as for RGView (`cargo-packager` for Windows/macOS, tar.gz for Linux, ZIP). Third-party notices via `cargo-about`, including ExifTool's licence.
- A search and filter box for the events list (the maintainer's request, 2026-12-05).
- A type-to-filter box in the Move to… and Add photos from… dialogs, sharing the events-list search (the maintainer's request, 2026-12-06).
- App icon, Help → About, short user guide in README with the recommended FastFoto settings (below).
- Windows Sandbox clean-install test. Mac and Linux builds marked untested unless tested.
- GitHub release.

---

## Recommended FastFoto FF-680W settings (for the user guide)

- **Resolution:** 600 dpi. **Format:** JPEG.
- **Enhancements:** if used, choose to create a separate enhanced copy (`_a`), so the untouched scan is kept.
- **Back of photos:** on, with automatic detection of writing (saved as `_b`).
- **Organisation:** turn on the prompt for subject and date, so each batch goes into its own subfolder. Use names like `2009-06 Queensland Holiday` so RGScan can read the date.
- **Before scanning:** sort prints into event piles first. That is far easier than sorting 20,000 files on screen. RGScan's split and merge handle the batches that don't line up.
