<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Changelog

Notable changes to RGScan, newest first. Dates are when the version was released.

## [0.6.0] - Unreleased (Phase 5, in progress)

Moving photos between events, loose scans, renamed folders.

### Added

- Milestone 5a, the model in `rgscan-core` (nothing new in the window yet):
  - Project files are now version 4. An event can take photos from several scan folders, so
    items are known by their folder and main file name, and `FastFoto_0001.jpg` from two
    folders can be in one event.
  - The file records the event's home folder and each source folder with its fingerprint,
    the home-folder items moved to other events, and a move still being saved. Version 1 to
    3 files are read as the home event of their folder.
  - Version 4 files of home events keep the home folder where RGScan 0.5.0 reads it, so
    0.5.0 leaves them alone as made by a newer version.
  - Moving photos between events (the maintainer's decisions, 2026-12-05): one operation, to
    a new event or an existing one, also used to move them back. Each photo keeps its
    choices. The receiving event is saved first, then the giving one; an interrupted move is
    finished later.
  - A check across all project files: a scan in two events, or moved out of its home event
    and in none, is found.
  - Moves are refused while an event is exported with its archive folder there, has an
    unfinished export, or was made by a newer RGScan.
- Milestone 5b, events with photos from several folders (no Move buttons yet):
  - Opening an event reads its home folder without the photos moved to other events, and
    the folder of each photo moved in, with only those photos, in one ExifTool read. A home
    event no longer takes back a photo it gave away as a new scan; new scans in a folder go
    to its home event.
  - Each photo is shown, checked and exported from its own folder. The preview table and
    the details panel show the folder of a photo from another folder.
  - A photo moved in whose file or folder is gone is kept in its place as missing, and the
    event still opens.
  - A photo in two events is an error in each ("This photo is also in …") and blocks their
    export. Photos moved out of a folder's event that no event has are a warning there.
  - Folder names are compared as the file system compares them: a folder renamed only by
    changing its letter case keeps its project, and is saved with its new name.
  - Projects can be found by id, for events made by moving photos (5c).
- Milestone 5c, moving photos in the window:
  - **Move to…** (toolbar and right-click menu): the selected photos to a new event (named in
    the dialog, with the other fields copied) or an existing one. **Add photos from…**: all
    the photos of another event or folder to the end of this one. One dialog says what will
    happen; the event is then opened afresh, so the undo history of both events is cleared.
  - Both project files are saved in order (the receiving event with its record, then the
    giving one, then the record cleared). An interrupted move is finished at the next
    Refresh or start-up.
  - Moves are refused, with nothing changed, while either event is exported with its
    archive folder there, has an unfinished export, was made by a newer RGScan, has unsaved
    changes, or has a scan folder that isn't available.
  - The events list shows events made by moving photos (in italics, with the folders their
    photos come from) and folders whose photos have all moved ("All photos moved").
  - **Bring back to this event…** for photos moved out of a folder's event that no event has,
    and a ⚠ "N photos in no event" note on that folder in the events list (the maintainer's
    request, 2026-12-06).
  - Photos returned by Bring back are no longer announced as "new photos added" (the
    maintainer's request, 2026-12-06).
- Milestone 5d, loose scans:
  - **Loose scans (N)** at the top of the events list: the scans directly in the scans root
    that are in no event yet. It opens like a folder; its photos can only be moved out (Move
    to… a new or existing event, or Add photos from… in another event). It has no project
    file, can't be edited or exported, and goes once every loose scan is in an event.
  - An event can hold loose scans; they are read and exported from the scans root, with
    `XMP-dc:Source` the file name. The preview table shows them as `Scans root/<file>`.
  - An event made by moving photos no longer lists the other files of the folders its photos
    come from as "ignored".
  - The sample generator's `--loose` option puts 6 loose scans (one with a back) in the
    scans root.

### Changed

- The warning line about loose scans at the top of the events list (Phase 1) is replaced by
  the Loose scans entry (the maintainer's decision 4a, 2026-12-05).
- Every exported file also gets `XMP-dc:Source`, the scan's path relative to the scans root
  (for example `2009-06 Queensland Holiday/FastFoto_0001.jpg`), since FastFoto names repeat
  across folders (the maintainer's decision, 2026-12-05). `XMP-xmpMM:PreservedFileName`
  stays the file name. This changes every export plan's fingerprint, so an event exported
  with 0.5.0 shows "changed since export".

### Docs

- SPECIFICATION §4 (loose scans), §8.3 (a photo in two events), §9 (`XMP-dc:Source`) and §13 (project file
  version 4, opening an event from several folders, recovery), §12 (moving photos, Bring
  back, the events list); ROADMAP Phase 5 (the
  maintainer's decisions) and Phase 6 (a search and filter box for the events list, shared
  with the Move dialogs).

## [0.5.0] - 2026-12-05 (Phase 4)

Export.

### Added

- Milestone 4a, the export plan (no files are written yet): `rgscan-core` works out every
  file an export will write, in sequence order (front, enhanced copy, back), with its final
  and temporary names, the exact tags (SPECIFICATION §9), the date tags that must stay as
  they are (Keep existing, Unknown), its file dates, and a fingerprint of the whole plan
  for "changed since export".
  - The orientation written combines the file's own orientation with RGScan's rotation.
  - The date-accuracy note reads "Date accuracy: date and time", "day only", "month only",
    "year only" or "unknown".
  - Kept dates as file dates: a date with no time gets the default time, and a partial date
    the 1st of its year or month (the maintainer's decision, 2026-12-03).
  - With the IPTC-IIM option, values longer than IPTC-IIM allows are shortened there on a
    whole character, with a warning in the preview.
  - `DigitalSourceType` confirmed against the IPTC vocabulary: `print`, "Digitised from a
    non-transparent medium".
- An included photo whose files are missing is now an error (it cannot be exported until it
  is excluded or its files are back).
- Milestone 4b, the file and ExifTool steps (not connected to the window yet):
  - The no-replace rename for files and folders: Windows `MoveFileExW` without replace,
    Linux `renameat2(RENAME_NOREPLACE)`, macOS `renamex_np(RENAME_EXCL)`; then a hard link;
    then check-then-rename (Linux and macOS). The method used is reported for the log. This
    is the one approved `unsafe` code, and CI allows it in that file only (the maintainer's
    decision, 2026-12-03).
  - Retries for brief locks: the rename and the temporary-file delete try again up to 5
    times over 2 seconds after a sharing violation or "access denied", reporting each
    retry; other errors fail at once.
  - The export folder: created as `<event folder>.rgscan-incomplete`, reopened for Resume,
    renamed to its final name at the end; only RGScan's own `*.rgscan-tmp.<ext>` files in
    it can be deleted; everything goes through the scans guard.
  - The scan's size, modified time and SHA-256 (read-only), and the free space on the
    archive drive.
  - The JSONL and CSV processing logs, with local times and the UTC offset; the JSONL log is
    synced to disk line by line, and Resume drops a line cut off by a crash.
  - ExifTool: the write command is built in one place, which refuses an output that is not
    a temporary file, is the scan itself or is under the scans root, and any tag name that
    is not a plain `Group:Name`. Values travel with `-ec` escapes. Reading back checks every
    tag, the dates left alone, the image data hash and the file date.
- Milestone 4c, the export run (not connected to the window yet):
  - The export as SPECIFICATION §10: free space, the incomplete folder, each file in order
    (stamp and hash the scan, clear a leftover temporary file, read the scan, write the copy,
    read it back and verify, check the scan is unchanged, hash the copy, give it its final
    name, check the scan again, log it), then the folder renamed to its final name. The
    first failure stops it, removes that file's temporary file and logs the reason.
  - Resume: checks the plan is unchanged and every logged file is still right, adopts a
    file renamed but not logged once it checks out, and continues; Cancel finishes the
    current file.
  - Progress for the window: "File 123 of 512 · about 4 min left" and the file's name (the
    maintainer's request, 2026-12-03).
  - The log records the rename methods used and where the time went (hashing, ExifTool).
  - Project files are now version 3: they hold the last export (folder, plan fingerprint,
    log, times, complete or not, files written), for "changed since export" and Resume.
    Version 2 files still open.
- Path lengths are measured on the longest path the export uses (the temporary name in the
  incomplete folder): a warning over 250 characters, and an error over what the system
  allows (the maintainer's request, 2026-12-03). The bundled ExifTool 13.64 was checked to
  write and read paths over 260 characters on Windows, and RGScan passes its
  `WindowsLongPath` option.
- Milestone 4d, export in the window:
  - **Validate** reads the archive again, shows the preview table with errors first, and
    says what it found. **Export…** opens the export dialog: what will be written and
    where, the errors (which block it), the warnings with one "I have checked these
    warnings" tick, then the progress line with the file being written and Cancel, then the
    result (files, warnings, time taken, Open folder) or why it stopped, with Resume.
  - The dialog covers the window and editing is locked while it is open; RGScan will not
    close while an export runs.
  - The project file records the export as it starts and ends. An unfinished export is
    offered again as **Resume export…** when the event is next opened.
  - The events list shows exported (green ●), changed since export (⚠) and export
    unfinished (orange ◐), from the project files, so without opening the events.
  - Durability (the maintainer's request, 2026-12-04): each verified copy is flushed to
    disk before its rename, and the event folder and archive root after the folder rename,
    where the drive supports it (logged). The log's time line now includes the flushing.
  - Folder in use (the maintainer's request, 2026-12-04): when every file is written and
    verified but the folder rename still fails after the retries, the export is not a
    failure. RGScan says "All N files exported and verified. The folder couldn't be renamed
    because it's in use — close any windows showing it, then press Finish." **Finish**
    tries only the folder rename. The project file records this state and Finish is offered
    again on reopening.
  - Project file version 3 also records that only the folder rename is left, and the plan's
    fingerprint when last saved (for the events list). 0.5.0 is not released yet, so the
    version number stays 3.
- Milestone 4e, checked by the maintainer on Windows: digiKam reads the dates, titles
  (including "(back)"), descriptions with the accuracy note, keywords, place, creator,
  copyright and orientation correctly, and a rating digiKam writes leaves the event
  "Exported"; Explorer's Details pane is right; on the archive's drive (internal NTFS)
  the native no-replace rename is used for files and the folder, and the folder names are
  flushed.

### Changed

- The export options (creator, copyright, file dates) now also count as a change to the
  event's plan, so changing them in Settings shows "changed since export".
- An exported event's own archive folder is no longer reported as a conflict (the
  maintainer's decision, 2026-12-05). Only whether the folder is there is checked, not its
  files:
  - unchanged: "Exported 2026-12-04, 11 files" in green, and the button reads **Already
    exported** (disabled);
  - changed since export: one error, "Changed since export. To export again, move or
    rename the archive folder first.", instead of one per file;
  - folder gone: "Exported earlier, archive folder not found", and it can be exported
    again with the usual checks.

### Docs

- SPECIFICATION §10: the export writes into `<event folder>.rgscan-incomplete` and renames
  it when every file is verified; the per-file order; the source checked before the rename;
  retries on sharing violations; the rename method logged; Resume inside the incomplete
  folder (the maintainer's decisions, 2026-12-03). §8.3 (missing files), §9 (the accuracy
  note, IPTC-IIM limits, empty fields, file dates of kept photos); ROADMAP Phase 4.
- SPECIFICATION §8.2 (path lengths during export) and §11 (`WindowsLongPath`, `-ec`).
- SPECIFICATION §10.1 (the progress line), §10.3 (Resume after an unlogged rename) and §13
  (project file version 3).
- SPECIFICATION §10.1 (flushing, the folder in use and Finish), §10.2 step 5 (flush before
  the rename), §10.3 (Resume and Finish offered from the window), §12.1 (Validate, Export,
  the dialog and the events-list icons) and §13 (the new project fields).
- SPECIFICATION §10.3: how an exported event is checked against the archive.

## [0.4.0] - 2026-12-03 (Phase 3)

Dating, naming and preview.

### Added

- Milestone 3a, the rules (no interface yet):
  - Dates: the Exact precision; typed dates (`2009-06-14`, `2009-06`, `2009`, also unpadded
    such as `2009-6-14`, normalised) checked against the precision; typed times (`14:30`,
    `9:05`); intervals of 1 s, 10 s, 30 s, 1 min, 5 min or custom whole seconds up to 24 h.
  - Numbering and dating as in SPECIFICATION §7.2: placeholders for Month and Year, anchors
    at Day and Exact precision, an error for an anchor earlier than the photo before it, an
    error for counting past the event's month or year, a warning for counting into the next
    day at Day precision, at most 9999 photos. Anchors are kept but not used at lower
    precisions, with a warning.
  - File and folder names from the template (§8): the template must contain `{seq}` and
    `{suffix}` and end in `.{ext}`; names are cleaned (tabs and line breaks become spaces),
    reserved names avoided, the event name shortened for the whole event to keep names
    within 180 characters, and paths over 250 characters get a warning. The three
    front-version policies; an enhanced copy with no original is never dropped.
  - The validator: errors that will block export (template, event name, start date or time,
    nothing included, the archive folder or a file already there, duplicate names, dating
    errors, existing dates with no decision) and warnings.
- Milestone 3b, the saved data:
  - Project files are now version 2. They also hold the event's name, description, keywords,
    place and date-accuracy note, its date settings (precision, start date and time,
    interval, existing-date decision), and each photo's anchor and existing-date decision.
    Version 1 files from 0.3.0 still open: the new fields come from the folder name and the
    settings, and the file is saved as version 2 at the next change (0.3.0 then leaves it
    alone, as made by a newer version).
  - Undo and redo also cover anchors, existing-date decisions, the precision, the start date
    and time, and the interval, one step per change (the maintainer's decision, 2026-12-02).
  - New settings, with defaults for older settings files: default time (12:00:00), default
    interval (1 min), filename template, front-version policy (both), creator, copyright,
    file dates (off) and IPTC-IIM (off).
  - Keywords are typed separated by `;` or `,`. Keywords and place names used in other
    events are gathered to suggest while typing (shown in milestone 3c).
- Milestone 3c, the editing screens:
  - The event panel: name, precision, start date, start time (Exact), interval (presets or
    custom seconds), the event-wide existing-date choice, description, keywords, place
    (location, city, state, country) and the date-accuracy note, with the event's problems
    above. Dates and times are checked as they are typed. Keywords and place names used in
    other events are suggested under the field; clicking one fills it in.
  - The selected photo panel: its problems, its anchor (typed, or `A` / Here to keep its
    current date), its existing-date choice, its new date and its archive file names.
  - The Settings dialog: default time, interval for new events, filename template (checked
    as it is typed, with an example name), front versions, creator, copyright, file dates
    and IPTC-IIM. The dialog scrolls when the window is low.
  - The grid's numbers, exclusions and warning marks now come from the calculated preview,
    so a photo left out by the Exclude choice shows as excluded and the others close up.
- Milestone 3d, the preview:
  - The preview table, shown instead of the thumbnails with the "Thumbnails | Preview table"
    switch: each photo's number, source files, existing date and its choice, new date and
    time, archive file names, status (Ready, Warning, Error, Missing, Left out, Excluded) and
    warnings. Clicking a heading sorts by it, and again the other way; sorting by number is
    the grid's order. The order of the photos is changed only in the grid. Clicking a row
    selects the photo (Ctrl and Shift as in the grid, Shift ranges in the table's order);
    ↑ ↓ Home End move through the rows; Enter or a double-click opens the large preview.
  - The status bar counts errors and warnings after the photo counts
    ("… · 0 errors · 2 warnings"), in red while there are errors and amber while there are
    warnings. The warnings include those found when grouping (a back with no front).
  - The archive is checked for a folder or files with the event's names, read in the
    background when the event opens, when its folder name changes, and on Refresh / F5.
    Only read: nothing is created.
  - If the archive root or the event's archive folder cannot be read (a drive missing,
    access denied, …), the event gets the error "Archive folder can't be read: …", which will
    block export, instead of the folder being taken as not there (the maintainer's decision,
    2026-12-03).
  - Suggestions can be chosen with the keyboard: ↓ and ↑ move through them, Enter uses the
    chosen one, Esc closes them (the maintainer's request, 2026-12-03).
  - "Remove anchor" in the selected photo panel, and "Delete anchor" in the right-click menu
    (for all selected photos), work at any precision, as one undo step (the maintainer's
    request, 2026-12-03).
- Keep existing (the maintainer's decisions, 2026-12-03): the photo keeps its place in the
  count and its file name uses the calculated date; at export (Phase 4) its date tags are
  not written. A kept date outside the photo's day, month or year at the event's precision
  gets the warning "Kept date … doesn't match this event (…)".
- Dates use jiff's calendar (`civil::Date`, `civil::DateTime`). chrono was chosen first but
  dropped before release, as it is now unmaintained (RUSTSEC-2026-0543); its maintainer
  recommends jiff. Slint still uses chrono internally, which is unaffected (the maintainer's
  decision, 2026-12-03).

### Changed

- The folder-name parser uses the new date types. No behaviour change.
- The status bar's "N warnings" (photos with grouping warnings, since 0.2.0) is now
  "N errors · N warnings" from the checks, as SPECIFICATION §12.1 shows it.
- `pin-project-lite` (used by Slint's dependencies) updated from 0.2.18, which has been
  yanked, to 0.2.19, so `cargo deny` passes.

### Docs

- SPECIFICATION §9 (keywords, place, suggestions) and §13 (project file versions, undo);
  ROADMAP Phase 3.
- SPECIFICATION §5.2 (an enhanced copy with no original), §7.1 (typed dates and times),
  §7.2 (anchors without a time, anchors at lower precisions, counting past the period, at
  most 9999 photos), §8.1 (template rules), §8.2 (tabs and line breaks) and §14 (jiff).
- SPECIFICATION §7.3 and §9 (Keep existing and Exclude), §12.1 (event and selected photo
  panels) and §12.2 (`A`).
- SPECIFICATION §7.2 (removing anchors at any precision), §9 (with "set file dates", a kept
  photo's file dates use its kept date), §12.1 (the preview table, the status bar, keyboard
  suggestions) and §12.2 (keys in the preview table and in suggestions).

## [0.3.0] - 2026-12-02 (Phase 2)

Review and ordering.

### Added

- Thumbnail grid in place of Phase 1's photo table. Each tile shows the photo (with the
  file's own orientation), its sequence number, a `b` badge for a back, a rotation badge, a
  warning sign, and "Excluded" or "File missing". Only the tiles near the view are built, so
  a 1,000-photo event stays responsive.
- Thumbnails are made on up to four worker threads, the visible ones first, and kept in a
  cache in RGScan's cache folder (`%LOCALAPPDATA%\RGScan\cache`), limited to 1 GB (oldest
  removed first). A thumbnail embedded in the file is shown first when there is one.
- Selection: click, Ctrl+click, Shift+click, arrow keys (with Shift to extend), Home/End,
  Ctrl+A. The selected photo's files, existing date, orientation, rotation and warnings are
  shown in the right-hand panel, with the ignored files below.
- Ordering: drag and drop (with an insertion line, and scrolling near the edges), Ctrl+←/→,
  Ctrl+Home/End.
- Exclude and restore (Delete, or the toolbar). Excluded photos get no number; the numbers
  after them close up.
- Rotation right, left, 180° and reset (R, Shift+R, Ctrl+R, the toolbar, or the right-click
  menu, which can also turn all photos). The front and its enhanced copy turn together; the
  back is turned on its own while the large preview shows it. A warning for PNG files.
- Undo and redo (Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z, and the toolbar), up to 200 steps per open
  event.
- Large preview (Enter, double-click or the menu): fitted to the window, B for the back, E
  for the enhanced copy, ← → for the other photos, Esc to close. The neighbours are loaded
  ahead.
- Project files in `<archive root>\_RGScan\projects`, created at the first change and saved
  after every change. An event with a project file is shown as *in progress* in the events
  list. Reopening an event restores its order, exclusions and rotations.
- Items whose files are missing are never dropped: they keep their place and choices, are
  listed in a notice and shown as missing, and come back when the files reappear. New files
  are added at the end. Nothing is saved while the scan folder or the scans root is
  unavailable (the maintainer's decisions, 2026-12-01).
- Changes that could not be saved because the folder or root was unavailable are saved
  automatically once it is reachable again: RGScan tries again every 5 seconds while any are
  unsaved, on Refresh (F5), at the next change, and when the event is reopened. The status
  stays "Not saved" meanwhile, and the notice is shown again only if the reason changes.
  Reopening the event before then shows the unsaved changes, not the older file. Closing
  RGScan with unsaved changes asks first: "Changes to <event> haven't been saved because
  <reason>. Close anyway?" Saves already under way are finished before RGScan exits (the
  maintainer's requests, 2026-12-01 and 2026-12-02; a 5-second retry rather than one on
  window activation, so no unstable Slint feature is needed).
- The log records why RGScan exits: the window closed, Close anyway, Quit in the first-run
  dialog, a renderer or event-loop error, or a panic. A panic is logged with its thread,
  location and a backtrace, and also written straight to `panic.log` in the log folder, in
  case RGScan ends before the log is written. An exit with no recorded reason is logged as
  such (the maintainer's request, 2026-12-02).
- A project file that cannot be read, or that was made by a newer RGScan, is left as it is.
- Settings and project files that start with a UTF-8 byte-order mark (as Notepad or
  PowerShell may save them) are read normally. Before, such a settings file was treated as
  unreadable: a copy was kept and RGScan started as if for the first time (the maintainer's
  request, 2026-12-02).
- `rgscan-samples --large` adds a 1,000-photo event.
- With `RGSCAN_CONFIG_DIR` set, the thumbnail cache is in `<dir>\cache` too.

### Changed

- Phase 1's photo table and ignored-files table are replaced by the grid and the right-hand
  panel (the maintainer's decision, 2026-12-01). Phase 3's preview table brings back a table
  view.
- A right-click on a photo that is not selected now selects only that photo before showing
  the menu; on a selected photo, the selection is kept, as in Explorer (the maintainer's
  request, 2026-12-01). The menu opens only once the grid shows the new selection;
  before, the old highlight could stay on screen behind the open menu (the maintainer's
  request, 2026-12-02).
- The status bar's photo count no longer includes missing photos; they are counted only as
  "N missing" (the maintainer's request, 2026-12-01).
- Fixed: opening an event while the grid kept the same size as for the previous one showed
  only one column of two or three photos, until the window was resized or scrolled. A newly
  opened event now starts from the grid's current size.
- The Slint deprecation warnings are fixed (the grid's `viewport-*` properties are now
  `content-*`), so the build has no warnings. No behaviour change.

### Docs

- SPECIFICATION §12.2 (keys, right-click), §12.3 (worker threads instead of rayon, the cache)
  and §13 (project file rules, saving once the folder is back, the byte-order mark, the
  exit reason in the log); ROADMAP Phase 2.
- ROADMAP Phase 5: when a folder with no project is opened, look for an unattached project
  with a matching fingerprint and offer to reconnect it (covers renamed event folders).
- CLAUDE.md: when testing the GUI, screenshots and input must target only RGScan's own
  window, never the full screen or the desktop.

## [0.2.0] - 2026-12-01 (Phase 1)

Library and event loading.

### Added

- Events list: the subfolders of the scans root in natural order, each with its status (all
  *new* for now). Hidden folders, `$RECYCLE.BIN` and `System Volume Information` are skipped.
  Refresh button and F5. The list reloads when the scans root changes.
- Opening an event lists its scans and groups them into photo items: `<name>.<ext>` front,
  `<name>_a.<ext>` enhanced copy, `<name>_b.<ext>` back, without regard to case. Items are in
  natural order (`IMG_2` before `IMG_10`). An enhanced copy or back with no front is its own
  item with a warning; files that would share one place (`0006.jpg` and `0006.tif`) stay
  separate, each with a warning. Other files, subfolders and links are listed as ignored and
  never touched.
- The existing metadata of all of an event's images is read in one ExifTool command. The photo
  list shows the existing capture date and the tag it came from (`EXIF:DateTimeOriginal`,
  `XMP-exif:DateTimeOriginal`, `XMP-photoshop:DateCreated`, `IPTC:DateCreated` +
  `TimeCreated`, or `EXIF:CreateDate`, first found), the orientation if it is not normal, and a
  warning for a file whose contents are not an image.
- The event's name, date and precision are suggested from its folder name
  (`2010-08-21 Emma 5th Birthday`, `2009-06 …`, `1987 …`, or no date).
- Settings: "Group enhanced copies (_a) and backs (_b) with their front" (on by default;
  settings files from 0.1.0 keep it on).
- ExifTool commands have a time limit of 30 seconds plus 200 ms per file. If ExifTool hangs,
  it is stopped, the command fails with a message, and ExifTool is restarted.
- Scans left directly in the scans root (JPEG, TIFF and PNG files outside any event folder)
  are counted, and a warning at the top of the events list says how many there are, such as
  "36 scans are in the scans root, not in an event folder." They are only counted, never
  opened (the maintainer's request, 2026-12-01).
- For development and testing only: the environment variable `RGSCAN_CONFIG_DIR` moves the
  settings and the application log to `<dir>/config` and `<dir>/logs`, and the window title
  then shows "test settings". Without it, nothing changes (the maintainer's request,
  2026-12-01).
- `rgscan-samples`, a development tool that makes a sample scans folder imitating FastFoto's
  output (`cargo run -p rgscan-samples -- "<new folder>"`). What it copies from FastFoto is a
  guess, to be checked against real scans.

### Docs

- The example birthday event in the specification now uses the name "Emma", and a test path
  that used the old name is renamed to match. No behaviour change.
- SPECIFICATION §7.3 lists the tags an existing date is read from; §10.4 says processing logs
  use local time with the UTC offset; §11 describes the ExifTool time limit. ROADMAP Phase 1
  and Phase 4 updated to match (the maintainer's decisions, 2026-12-01).
- CLAUDE.md: a new rule never to read, change or test against the maintainer's real settings
  or photo archive folders; use a sample scans root and `RGSCAN_CONFIG_DIR` instead.
- SPECIFICATION §4 and §13, and ROADMAP Phase 1 and Phase 5 (loose scans could later be split
  into events), updated to match.

## [0.1.0] - 2026-12-01 (Phase 0)

Foundation.

- Cargo workspace: `rgscan-core`, `rgscan-files`, `rgscan-metadata`, `rgscan-app`, laid out as
  in RGView (Slint 1.19, edition 2024, `dist` profile with full LTO).
- The window opens without a console window on Windows. Renderer: OpenGL (FemtoVG) first, then
  software, with RGView's check for a renderer that fails before its first frame. The GPU
  (wgpu) renderer is not included (the maintainer's decision, 2026-11-30).
- Settings file `settings.json` in the OS config folder (`%APPDATA%\RGScan` on Windows),
  created on first run. A settings file that cannot be read is kept as a copy, never
  overwritten.
- First-run dialog to choose the scans root and the archive root. They must be existing
  folders, not the same folder and not inside each other; the scans root must not contain
  RGScan's own folders.
- Minimal Settings dialog: the two roots and an optional ExifTool to use instead of the
  bundled one.
- Application log with `tracing`: rolling files in the OS data folder
  (`%LOCALAPPDATA%\RGScan\logs` on Windows), 5 MB each, newest three kept. Every ExifTool
  command and its output are logged.
- ExifTool runs as one persistent process (`-stay_open`), started in the background. Its
  version is shown in the status bar. A missing ExifTool or Perl gives a clear message.
- Scans-root guard: every file write, rename or delete in RGScan is checked against the scans
  root and refused there, with tests.
- `replace_own_file`: the only replacing rename, limited to RGScan's own settings, project and
  log files (the maintainer's decision, 2026-11-30; recorded in CLAUDE.md).
- GitHub Actions: format, source checks, `cargo deny`, third-party notices, clippy and tests on
  Windows and Linux; macOS on tags or when started by hand, as in RGView.

### Bundled ExifTool

- **ExifTool 13.64**, downloaded 30 November 2026 via <https://exiftool.org> (the download
  links point to SourceForge, `https://sourceforge.net/projects/exiftool/files/`). Both files
  match the SHA-256 sums in exiftool.org's `checksums-13.64.txt`:
  - Windows 64-bit package `exiftool-13.64_64.zip`:
    `72c29c44d1e860eebcaefa71692d979af9858fe9a6d7d791a5e7f1dac77804af`
  - Perl distribution `Image-ExifTool-13.64.tar.gz`:
    `dcb9f6be1f6705ee826a92d1522e3fec1d0b3749cdc061b03c46873d5fe204fc`
- Kept in `tools/exiftool/` (see its README for exactly what was kept).
