# RGScan — Specification

Version: 1.0 draft (30 November 2026)
Licence: GPL-3.0-or-later · Copyright "the RGScan authors"
Repository: github.com/Rghezzi69/RGScan

---

## 1. Purpose

RGScan prepares scanned analogue photographs for long-term archiving. It is built for one home user digitising a family collection of about 20,000 prints with an Epson FastFoto FF-680W (600 dpi JPEG). It also works with any scanner that produces JPEG, TIFF or PNG files.

For one event at a time, RGScan helps the user to:

- review the scans (front and back) as thumbnails and large previews
- put them in the right order and leave out rejects
- correct orientation without recompressing
- give the event a name, a date (exact, approximate or unknown) and a description
- calculate a date and time for every photo
- write that information into each photo's own metadata with ExifTool
- export renamed archive copies, leaving the original scans untouched
- produce a permanent processing log

RGScan does **not** change image pixels. Archive files are the original scans, byte for byte in their image data, with new metadata and a new name.

## 2. Core principles

1. **Originals are never modified.** RGScan opens source files read-only. No feature writes to, renames, moves or deletes a source file.
2. **Nothing is written until Export.** Ordering, exclusions, rotation, dates and event details are stored as settings in a project file. The archive is written only when the user presses Export, after reviewing a full preview.
3. **The photo carries its own information.** Dates, event name, description, place and source filename are written into standard EXIF/XMP metadata. The project file and logs are a convenience, not the only record.
4. **Never overwrite silently.** Any existing destination file stops the export for that event until the user resolves it. RGScan never appends "copy", "(1)" or similar.
5. **Verify everything written.** Every exported file is read back. Its metadata must match what was intended, and its image data must hash identically to the source.
6. **Repeatable.** The same sources and the same project settings always produce the same filenames and metadata.
7. **Approved behaviour does not change silently.** Once a phase is approved, later phases may change its behaviour only when asked, and the change must be recorded in CHANGELOG.md with updated tests.
8. **Cross-platform.** Windows 11 is the primary platform. Linux and macOS builds are produced from the same code.

## 3. Terminology

| Term | Meaning |
|---|---|
| **Scan** | A file produced by the scanner. Never modified. |
| **Photo item** | One physical photograph, made up of its scan files: front (required), enhanced front (`_a`, optional), back (`_b`, optional). |
| **Scans root** | The folder that holds all scan folders (e.g. `Photo Archive\01 Scans`). |
| **Archive root** | The folder that holds the exported archive (e.g. `Photo Archive\02 Archive`). |
| **Event** | A set of photo items from one occasion, holiday or period. Usually it is one scan folder, but it can be split from or merged with other folders (Phase 5). |
| **Project file** | RGScan's saved settings for one event (order, exclusions, rotations, dates, metadata, export state). |
| **Date precision** | How much of the date is known: *Exact* (date and time), *Day*, *Month*, *Year* or *Unknown*. |
| **Anchor** | A photo item given a known date (and optionally a time). Later items count on from it. |
| **Sequence number** | Four-digit position of a photo item within its event, starting at `0001`. |

## 4. Folder structure

```
Photo Archive\
├── 01 Scans\                          ← scans root (FastFoto output; read-only to RGScan)
│   ├── 2009-06 Queensland Holiday\
│   │   ├── FastFoto_0001.jpg
│   │   ├── FastFoto_0001_a.jpg        (enhanced copy, if enabled in FastFoto)
│   │   ├── FastFoto_0001_b.jpg        (back of photo, if writing was detected)
│   │   └── …
│   └── 2010-08-21 Emma 5th Birthday\
├── 02 Archive\                        ← archive root (RGScan output)
│   ├── 2009-06 Queensland Holiday\
│   │   ├── 2009-06 Queensland Holiday 0001.jpg
│   │   ├── 2009-06 Queensland Holiday 0001_back.jpg
│   │   └── …
│   └── 2010-08-21 Emma 5th Birthday\
└── 02 Archive\_RGScan\                ← RGScan data, kept with the archive
    ├── projects\   (one .rgscan.json per event)
    └── logs\       (CSV + JSON per export)
```

- The two roots can be anywhere, including different drives. They are chosen on first run and changed in Settings.
- The archive root must not be inside the scans root, or the reverse. RGScan refuses this configuration.
- Only the subfolders of the scans root are events. Scans directly in the scans root belong to no event until moved to one. Since Phase 5d (the maintainer's decision, 2026-12-05) they appear at the top of the events list as **Loose scans (N)**, N being the photo items in no event yet, with "In the scans root, in no event yet" as a warning, so they are never silently missed (this replaces the warning line of Phase 1). The entry opens like a folder, but its photos can only be moved out of it, with Move to… (to a new event or an existing one) or, from another event, Add photos from…; it has no project file, its fields and photos can't be edited, and it is never exported. Photos can't be moved back into it. The entry goes once every loose scan is in an event.
- Project files and logs live under the archive root, so they travel with the archive.
- There are no Working Files or Viewing Copies folders. The archive files are already JPEGs that any viewer can open.
- RGScan never deletes scans after export. Whether to keep `01 Scans` once an event is archived is the user's decision, made outside the app.

**Storage estimate:** a 6×4" print at 600 dpi is about 3600 × 2400 px, roughly 3–5 MB as JPEG. 20,000 photos is about 60–100 GB per copy, plus backs and enhanced copies where present.

## 5. Supported files

| Format | Read | Export (metadata only) | Notes |
|---|---|---|---|
| JPEG (`.jpg`, `.jpeg`) | ✓ | ✓ | Primary format (FastFoto) |
| TIFF (`.tif`, `.tiff`) | ✓ | ✓ | |
| PNG (`.png`) | ✓ | ✓ | Rotation by orientation flag is ignored by some viewers. RGScan warns. |

Other files in a scan folder (e.g. `Thumbs.db`, `.DS_Store`, sidecars, documents) are listed as *ignored* and never touched. Extensions are matched case-insensitively. The archive file keeps the source's extension, normalised to lower case (`.JPG` → `.jpg`, `.jpeg` stays `.jpeg`).

### 5.1 Photo item grouping

Files are grouped into photo items by stem:

| Source file | Role |
|---|---|
| `<stem>.<ext>` | Front (original) |
| `<stem>_a.<ext>` | Front, enhanced by FastFoto |
| `<stem>_b.<ext>` | Back |

- A `_a` or `_b` file without a matching front is shown with a warning and treated as its own photo item, unless the user excludes it.
- Grouping can be turned off in Settings for scanners that use `_a`/`_b` differently.
- The suffix patterns should be confirmed against real FastFoto output during Phase 1 (see §15).

### 5.2 Which front versions are archived

A library setting decides this:

- **Both, if present** (default): original → `…0001.jpg`, enhanced → `…0001_enhanced.jpg`
- **Original only**
- **Enhanced if present, otherwise original** (exported as `…0001.jpg`)

The back, if present, is always archived as `…0001_back.jpg`.

An enhanced copy with no original is never dropped. Under **Enhanced if present, otherwise original** it is the main photo and gets the plain name (`…0001.jpg`); under **Both** and **Original only** it is archived as `…0001_enhanced.jpg` (the maintainer's decision, 2026-12-03).

## 6. Event folder name parsing

When an event is opened, RGScan suggests an event name and date from the folder name. The user can edit both. Recognised patterns (separators: space, `_` or `-` after the date):

| Folder name | Suggested date | Precision | Event name |
|---|---|---|---|
| `2010-08-21 Emma 5th Birthday` | 21 Aug 2010 | Day | Emma 5th Birthday |
| `2009-06 Queensland Holiday` | Jun 2009 | Month | Queensland Holiday |
| `1987 Christmas` | 1987 | Year | Christmas |
| `Grandma's 80th` | — | Unknown | Grandma's 80th |

FastFoto's own subject/date subfolder naming should be added to the parser once confirmed with real scans (§15).

## 7. Dating

### 7.1 Event date settings

| Field | Notes |
|---|---|
| Precision | Exact / Day / Month / Year / Unknown |
| Start date | To the chosen precision |
| Start time | Exact precision only. Otherwise the default time is used. |
| Default time | 12:00:00. Noon keeps the calendar date safe if any software applies a time-zone shift. Changeable in Settings. |
| Interval | 1 s, 10 s, 30 s, 1 min (default), 5 min or custom (whole seconds, 1 s – 24 h) |

Dates are typed as `2009-06-14`, `2009-06` or `2009`, checked as they are typed, and must match the precision. Unpadded input such as `2009-6-14` is accepted and normalised. Times are typed as `14:30` or `14:30:15` (24-hour). Years from 1800 to 2199 are accepted (the maintainer's decision, 2026-12-02).

### 7.2 Calculation

- The first included photo item gets the start date and time. Each later included item gets the previous time plus the interval.
- Excluded items get no date and no sequence number.
- **Anchors** (Day and Exact precision only): any item can be given its own date (and optionally a time). Counting restarts from each anchor. Typical use: "first photo from day 3 of the holiday was 16 June".
- An anchor with a date but no time: if counting has already reached that day, it carries on; if counting is still on an earlier day, the photo gets the anchor's date at the default time; if counting is already past that day, it is an error (the maintainer's decision, 2026-12-03).
- If the precision is changed to Month, Year or Unknown, anchors are kept but not used, and are shown greyed out with a warning (the maintainer's decision, 2026-12-02). They can still be removed at any precision, with "Remove anchor" in the selected-photo panel or "Delete anchor" in the right-click menu (the maintainer's request, 2026-12-03).
- If an anchor is earlier than the time the counting has already reached, that is an error, and export is blocked until it is fixed.
- Month and Year placeholders (EXIF needs a full date): Month → 1st of the month at the default time; Year → 1 January at the default time. Counting continues from there. If counting runs past the month or year, that is an error (choose a shorter interval). At Day precision, counting that runs into the next day gets a warning.
- An event has at most 9999 included photos (four-digit sequence numbers).
- Unknown: no capture date is written. Items keep their sequence order.
- All times are local, with no time-zone offset written. Calculations must be correct across hours, midnight, month ends, 29 February and year ends.

### 7.3 Existing capture dates in the scans

If a scan already has a capture date, the preview shows it, with the tag it came from, and the item gets a warning. The user chooses, for the event or per item: **Replace** (default once confirmed), **Keep existing**, or **Exclude**. Export is blocked until a choice is made.

- **Keep existing** leaves the scan's date tags as they are: none of the capture date tags or the partial date in §9 is written. All the other event metadata is still written. The photo still takes its place in the count (§7.2), so switching a photo between Keep and Replace never moves the other photos' dates and times. Its file name uses the calculated date, like the others (the maintainer's decisions, 2026-12-03).
- If a kept date falls outside the photo's period at the event's precision (another day at Day or Exact precision, another month at Month, another year at Year), the preview warns: "Kept date 2011-03-05 doesn't match this event (2009-06)". This is a warning, not an error. A kept date that is less precise (`2009` in a Day event in 2009) matches.
- **Exclude** leaves the photo out, as if it were excluded in the grid: it gets no number and the numbers after it close up.
- The event's choice applies to every photo that has an existing date, unless the photo has its own.

The existing date is the first one found in this order: `EXIF:DateTimeOriginal`, `XMP-exif:DateTimeOriginal`, `XMP-photoshop:DateCreated` (may be only a year or month), `IPTC:DateCreated` with `IPTC:TimeCreated`, and `EXIF:CreateDate`. Empty or zero dates count as no date.

FastFoto may store the scan time as the capture date. If samples show this (§15), RGScan detects it and labels it "scan date". Replace is then preselected, but the user still confirms it.

## 8. Filenames

### 8.1 Default template

```
{date} {event} {seq}{suffix}.{ext}
```

| Token | Output |
|---|---|
| `{date}` | Date at the event's precision: `2009-06-14`, `2009-06`, `2009`, or `Undated` |
| `{time}` | `HHMM`, 24-hour (optional token, not in the default) |
| `{event}` | Event name, sanitised |
| `{seq}` | Four-digit sequence number, `0001`–`9999` |
| `{suffix}` | empty (front), `_enhanced`, `_back` |
| `{ext}` | Source extension, lower case |

Examples:

```
2010-08-21 Emma 5th Birthday 0001.jpg
2010-08-21 Emma 5th Birthday 0001_back.jpg
2009-06 Queensland Holiday 0042.jpg
Undated Grandma's 80th 0007.jpg
```

With anchors across several days, `{date}` uses each item's own date (e.g. `2009-06-16 Queensland Holiday 0043.jpg`).

The template must contain `{seq}` and `{suffix}`, so no two files get the same name, and must end in `.{ext}`, so every file keeps its extension. Other templates are refused in Settings (the maintainer's decisions, 2026-12-02 and 2026-12-03).

The time is left out by default, because for most prints it is invented. The sequence number already gives the order. Users who want the time can add `{time}` to the template in Settings.

The archive event folder is named `{date} {event}` using the event's start date at its precision.

### 8.2 Sanitising rules

- Replace `< > : " / \ | ? *` and control characters with nothing (or `-` for `/` and `:`). Tabs and line breaks become spaces (the maintainer's decision, 2026-12-03). Collapse repeated spaces.
- Trim trailing spaces and dots.
- Avoid Windows reserved names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`9`, `LPT1`–`9`).
- Keep apostrophes, brackets, accented characters and other Unicode letters.
- Filename at most 180 characters (the event name is shortened if needed, with a warning). Path lengths are measured on the longest path the export uses: the temporary name inside `<event folder>.rgscan-incomplete` (the maintainer's request, 2026-12-03). Over 250 characters gets a warning, as some programs cannot open such paths. Longer than the system allows is an error that blocks export: on Windows 32,760 characters, as RGScan and the bundled ExifTool use long paths (ExifTool's `WindowsLongPath` option, checked with ExifTool 13.64 on 2026-12-03); 1,023 bytes on macOS and 4,095 on Linux.

### 8.3 Conflicts

Before export can be approved, the validator checks for:

- duplicate destination names within the event
- destination files or folders that already exist
- the same photo in more than one event (Phase 5): "This photo is also in "Christmas 1987". A photo can be in only one event: move it out of one of them before exporting." It is an error in each of the events and blocks their export. Folder names are compared as the file system compares them, so a folder renamed only by changing its letter case on Windows is the same folder.
- an archive root or archive event folder that cannot be read (a drive missing, access denied, …): "Archive folder can't be read: <reason>" (the maintainer's decision, 2026-12-03)
- an included photo whose files are missing from the scan folder (it keeps its place, but cannot be exported until it is excluded or its files are back)

Any conflict is shown in the preview and blocks export.

## 9. Metadata

ExifTool writes and reads all metadata. Every exported file gets:

| Purpose | Tags written | Value |
|---|---|---|
| Capture date | `EXIF:DateTimeOriginal`, `EXIF:CreateDate`, `EXIF:ModifyDate`, `XMP-exif:DateTimeOriginal`, `XMP-xmp:CreateDate` | Calculated date/time (omitted if Unknown) |
| Honest partial date | `XMP-photoshop:DateCreated` | `2009-06-14T12:01:00`, `2009-06` or `2009` (XMP allows truncated dates) |
| Title | `XMP-dc:Title` | Event name (back: "Event name (back)") |
| Description | `XMP-dc:Description`, `EXIF:ImageDescription` | Event description, if entered |
| Event | `XMP-iptcExt:Event` | Event name |
| Keywords | `XMP-dc:Subject` | Event keywords |
| Place | `XMP-iptcCore:Location`, `XMP-photoshop:City`, `XMP-photoshop:State`, `XMP-photoshop:Country` | If entered |
| Source type | `XMP-iptcExt:DigitalSourceType` | IPTC code for a scanned print: `http://cv.iptc.org/newscodes/digitalsourcetype/print`, "Digitised from a non-transparent medium" (checked against the IPTC vocabulary, 2026-12-03) |
| Traceability | `XMP-xmpMM:PreservedFileName` | Source filename, e.g. `FastFoto_0001.jpg` |
| Source path | `XMP-dc:Source` | The scan's path relative to the scans root, with `/`, e.g. `2009-06 Queensland Holiday/FastFoto_0001.jpg`. FastFoto names repeat across folders, so the file name alone doesn't trace a photo (the maintainer's decision, 2026-12-05) |
| Orientation | `EXIF:Orientation` | Only if the user rotated the item |
| Creator / copyright | `XMP-dc:Creator`, `XMP-dc:Rights`, `EXIF:Artist`, `EXIF:Copyright` | Optional global settings, empty by default |
| Date accuracy note | appended to Description after a blank line: "Date accuracy: date and time", "day only", "month only", "year only" or "unknown", by precision | Only if the user ticks the event's "Add date accuracy note" box (off by default) |

Optional settings (off by default):
- Set file system dates (`FileModifyDate`, and `FileCreateDate` where the OS supports it) to the capture date. A photo whose existing date is kept (§7.3) gets its kept date as its file dates, matching the date in its metadata (the maintainer's decision, 2026-12-03).
- Also write legacy IPTC-IIM fields (Keywords, ObjectName, Caption-Abstract), as UTF-8. IPTC-IIM allows 64 bytes for a keyword and for ObjectName and 2000 for Caption-Abstract: longer values are shortened there on a whole character, with a warning in the preview; XMP keeps them whole.

All other existing metadata in the scan is preserved.

For a photo whose existing date is kept (§7.3), the capture date tags and the honest partial date are not written at all, so its own dates stay as they are; every other row of the table is written as usual (the maintainer's decision, 2026-12-03). With "set file dates" on, its file dates are its kept date; a kept date with no time gets the default time, and a partial one (`2009`, `2009-06`) the 1st of its year or month at the default time (the maintainer's decisions, 2026-12-03).

Text fields that are empty (description, keywords, place, creator, copyright) are not written, so whatever the scan already holds there is kept. The orientation written combines the file's own orientation with RGScan's rotation, so the archive copy shows as the preview did.

Keywords are typed separated by `;` or `,`; spaces around them are trimmed and repeats dropped. Place has four fields: Location, City, State and Country. While typing a keyword or place name, RGScan suggests matching ones already used in other events, so the spelling stays the same across events (the maintainer's decisions, 2026-12-02).

These fields are chosen so that digiKam, Windows Explorer, Lightroom and phone galleries show the date, title and keywords. digiKam compatibility is checked in Phase 4.

## 10. Export

### 10.1 Per event

1. Validate. The preview must show no errors, and all warnings must be acknowledged (one tick for all of them). Editing is locked while the export runs.
2. Freeze the export plan: every file's source, final and temporary names, tags, file dates and orientation, worked out in `rgscan-core`, with a fingerprint of the whole plan.
3. Check free space on the archive drive: at least 110% of the total size of the files to be written.
4. Create the folder `<event folder>.rgscan-incomplete` in the archive root. If anything is already at that path or at the final folder name, stop.
5. Export each photo item in sequence order (§10.2), front, then enhanced copy, then back.
6. When every file is written and verified, rename `<event folder>.rgscan-incomplete` to the event folder name with the no-replace rename (§10.2 step 6). If the final name exists by then, stop and leave the incomplete folder as it is. The archive never holds a partial event under its final name (the maintainer's decision, 2026-12-03). After the rename, the event folder and the archive root are flushed to disk where the system and drive support it, so the new names survive a power cut; the log notes whether they were flushed (the maintainer's request, 2026-12-04).
   - **Folder in use** (the maintainer's request, 2026-12-04): if every file is written and verified but the folder rename still fails after the retries (Explorer or digiKam has the folder open, for example), the export is not reported as failed. RGScan shows "All N files exported and verified. The folder couldn't be renamed because it's in use — close any windows showing it, then press Finish." **Finish** tries the folder rename again and does nothing else (it checks that the log has every file, but writes and re-verifies nothing). The project file records this state, and Finish is offered again when the event is reopened. Any other rename failure is shown the same way, with its reason.
7. Write the logs and mark the event as exported in its project file.
8. Show a summary: files written, warnings, time taken, and a button to open the folder. While the export runs, the progress reads "File 123 of 512 · about 4 min left" with the name of the file being written (the maintainer's request, 2026-12-03); the estimate starts after the first file.

### 10.2 Per file

1. Record the source's size, modified time and SHA-256, and its `ImageDataHash` (read by ExifTool, read-only).
2. If a temporary file of this name is left from an interrupted export, delete it. This is the only delete RGScan makes in the archive: only a `*.rgscan-tmp.<ext>` file inside the export's own `.rgscan-incomplete` folder, never under the scans root.
3. Run ExifTool with `-o <dest>.rgscan-tmp.<ext>` and the tag arguments. This writes a new file with the new metadata and leaves the source untouched. ExifTool refuses to write over an existing output file. The command is built in one place, which refuses an output under the scans root or equal to the source, and the options that change files in place.
4. Read back the temporary file. Every written tag must match; date tags that are not written (Keep, Unknown) must be as in the source. Its `ImageDataHash` must equal the source's (image data unchanged).
5. Confirm the source's size and modified time are unchanged (before the rename, so a source that changed never gets a final name). Hash the temporary file (SHA-256, for the log and Resume), then flush it to disk (`File::sync_all`, `FlushFileBuffers` on Windows), so a file logged as written is on the disk (the maintainer's request, 2026-12-04).
6. Rename the temporary file to its final name without replacing anything. Use the platform's no-replace rename: Windows `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`; Linux `renameat2(RENAME_NOREPLACE)`; macOS `renamex_np(RENAME_EXCL)`. If the file system refuses it, use a hard link and then remove the temporary file; if that is refused too, check-then-rename. The method used is logged for each export (the maintainer's request, 2026-12-03). Never use plain `std::fs::rename`, which replaces existing files on Windows.
7. Confirm the source's size and modified time are still unchanged, and append a log entry.

The rename and the guarded delete are retried up to 5 times over about 2 seconds when they fail with a sharing violation or access denied (antivirus, the search indexer and cloud sync briefly lock new files). Each retry is logged; any other error fails at once (the maintainer's decision, 2026-12-03).

If any step fails, delete that file's temporary file, record the failure, and stop the export. Files already completed stay in the `.rgscan-incomplete` folder and are listed.

### 10.3 Interruption and re-export

- The JSON log is appended one line per file as the export runs, and synced to disk. After a crash or cancel, **Resume** works inside the `.rgscan-incomplete` folder: it checks each logged final file (exists, SHA-256 matches), deletes leftover temporary files, and continues from the first unfinished item. Resume is offered only while the plan is unchanged; otherwise the user is asked to move the incomplete folder aside first. Cancel finishes the current file, then stops. A file that already has its final name but is not in the log (an interruption between its rename and its log line) is checked like a new copy (tags, dates, image data hash) and kept only if it is right; otherwise Resume stops and asks for the folder to be moved aside.
- Export reads the archive again before showing what it will do. An unfinished export of the event (its `.rgscan-incomplete` folder is there and the project file records it) makes the button read **Resume export…** (or **Finish export…**, above), also after RGScan is restarted. An unfinished folder that is not the event's last export, or one whose plan has changed, is not resumed: RGScan explains, and offers to open the archive root so it can be moved aside.
- After an event has been exported, any change to its project shows "changed since export". Re-exporting needs the old archive event folder to be removed or renamed by the user first. RGScan opens the folder for them but never deletes it.
- An event whose last export is complete is checked against the archive by whether its archive event folder (the one recorded in the project) is there. Only the folder's presence is checked: its files are not re-hashed or verified, since digiKam and other programs may write to them later.
  - **Exported, unchanged, folder there:** the archive folder and its files are not reported as conflicts. The status bar shows "Exported 2026-12-04, 11 files" in green, and the Export button reads **Already exported** and is disabled.
  - **Changed since export, folder there:** the folder and per-file conflicts with it are replaced by one error: "Changed since export. To export again, move or rename the archive folder first." Export stays blocked, and the dialog offers to open the archive root. This applies even if the change gives the event a new folder name.
  - **Folder no longer there:** RGScan shows "Exported earlier, archive folder not found", and the event can be exported again with the usual checks.

### 10.4 Processing log

Per export, in `_RGScan\logs\`:
- `<event folder name> <export timestamp>.csv`, UTF-8 with BOM so Excel opens it correctly
- `<event folder name> <export timestamp>.jsonl`

Times in these logs (the export timestamp and the per-file times) are local time with the UTC offset, for example `2026-12-01T14:03:12+10:00`. The application's debug log uses UTC.

Fields: source path, source filename, role (front/enhanced/back), source size, source SHA-256, image data hash, final path, final filename, sequence, precision, assigned date/time, interval, rotation, tags written, existing-date decision, export timestamp, RGScan version, ExifTool version, result, warnings.

## 11. ExifTool integration

- **Bundled.** Windows: the official 64-bit Windows package (`exiftool.exe` plus `exiftool_files\`). macOS/Linux: the Image-ExifTool Perl distribution, run with the system `perl`. A missing Perl gives a clear error. Perl is still shipped with current macOS, but check this on macOS 26.
- Settings can point to a different ExifTool. The status bar shows the version in use.
- Run as one persistent process (`-stay_open True -@ -`). Commands are passed as argument lists, never as shell strings. Use `-charset filename=utf8` and UTF-8 argument files, so paths with spaces, apostrophes and accents work on Windows. Every write and read-back command also passes `-api WindowsLongPath=1`, so paths over 260 characters work on Windows. Tag values are passed with ExifTool's `-ec` escapes (`\n` for a line break), so an argument never holds a line break.
- Reading an event: one batched `-json -n` call for all files in the folder.
- All commands, output and errors go to the application log. Commands for exports also go into that export's log.
- Every command has a time limit: 30 seconds plus 200 ms per file. If ExifTool does not finish in time, it is stopped, the command fails with a clear message, and a new ExifTool process is started.
- Only the `metadata` module talks to ExifTool.

## 12. User interface

Framework: the same as RGView and RGDraw. Claude Code should confirm the GUI crate and version from RGView's `Cargo.toml` and match it, including the OpenGL renderer choice that proved reliable on the maintainer's Windows PC.

### 12.1 Main window

```
┌──────────────────────────────────────────────────────────────────────────────┐
│ RGScan   [Scans root ▾]  [Archive root ▾]                  ⚙ Settings   ?    │
├───────────────┬───────────────────────────────────────────┬──────────────────┤
│ EVENTS        │  Thumbnails | Preview table               │ EVENT            │
│ ● 1987 Xmas   │ ┌────┐┌────┐┌────┐┌────┐┌────┐┌────┐      │ Name  [        ] │
│ ◐ 2009-06 QLD │ │0001││0002││0003││0004││ ✕  ││0005│      │ Date  [2009-06 ] │
│ ○ 2010-08-21  │ │ ⟲ b││    ││   b││    ││excl││    │      │ Precision [Month]│
│   Emma 5th    │ └────┘└────┘└────┘└────┘└────┘└────┘      │ Interval  [1 min]│
│ ○ Grandma's   │ ┌────┐┌────┐ …                            │ Description      │
│               │                                           │ Keywords         │
│ ○ new         │                                           │ Place            │
│ ◐ in progress │                                           │──────────────────│
│ ● exported    │                                           │ SELECTED PHOTO   │
│ ⚠ changed     │                                           │ source, dates,   │
│               │                                           │ anchor, warnings │
├───────────────┴───────────────────────────────────────────┴──────────────────┤
│ 248 photos · 9 backs · 3 excluded · 0 errors · 2 warnings   [Validate][Export]│
│ ExifTool 13.xx ✓                                                              │
└──────────────────────────────────────────────────────────────────────────────┘
```

- **Events list:** scan subfolders, with status icons: new (○), in progress (◐), exported (● green), changed since export (⚠) and export unfinished (◐ orange: Resume or Finish waiting). Click to open. "Changed since export" compares the export's plan fingerprint with the plan as it was when the project was last saved, so the list shows it without opening the event; an open event is compared with today's settings.
  - Phase 5c: events made by moving photos are listed by their name, in italics, with "Photos from <folder>" (or "from N folders") underneath, sorted among the folders by name; one with no photos left is not listed. A folder whose photos have all moved shows "All photos moved" in grey; it still opens, so photos can be added back. A folder with photos moved out that no event has shows ⚠ "N photos in no event" (the maintainer's request, 2026-12-06); this is worked out from all the project files when the list is read.
- **Moving photos** (Phase 5c): **Move to…** (toolbar and right-click menu) moves the selected photos to a new event or an existing one; **Add photos from…** moves all the photos of another event or folder to the end of this one. One dialog lists the events, asks for the new event's name (suggested: this event's name with " (2)"; its other fields and date settings are copied), and says what will happen; the move is the confirmation. Each photo keeps its rotations, anchor, existing-date choice and exclusion, and goes to the end. Afterwards the event is opened afresh (the new event after Move to → New event), so the undo history of both events is cleared. A move is refused while either event is exported with its archive folder there, has an unfinished export, was made by a newer RGScan, has unsaved changes, or has a scan folder that isn't available; nothing is changed then. The open event's latest changes are saved first.
- **Bring back to this event…** (Phase 5c, the maintainer's request, 2026-12-06): shown above the photos of a folder's event when photos moved out of it are in no event. After confirmation they come back at the end of the event, without their earlier choices (those were in the project file that is gone).
- **Validate and Export** (above the photos): Validate reads the archive again, shows the preview table sorted by status (errors first) and a line with what it found. Export opens the export dialog (§10.1): what will be written and where, the errors (which block it) and the warnings with one "I have checked these warnings" tick; then the progress line, the file being written, a progress bar and Cancel; then the result (files, warnings, time taken, Open folder) or why it stopped, with Resume or Finish. The dialog covers the window, editing is locked while it is open, and RGScan will not close while an export runs.
- **Thumbnail grid:** sequence number, a back-present badge (`b`), a rotation badge and an excluded overlay. Drag and drop to reorder, multi-select with Ctrl/Shift.
- **Preview table:** shown instead of the thumbnails with the "Thumbnails | Preview table" switch. One row per photo: sequence number, source file(s), existing date and its choice, new date/time, destination filename(s), status (Ready, Warning, Error, Missing, Left out, Excluded) and warnings. Clicking a heading sorts by that column, and again the other way; sorting by number is the grid's order. Sorting is for viewing only: the order is changed only in the grid. Rows select as tiles do (Shift ranges follow the table's order), and the selected photo panel shows the selected row.
- **Large preview:** double-click or Enter. Shows the front with a toggle to the back (`B`) and the enhanced copy (`E`). Uses the arrow keys to move between photos.
- **Event panel:** the event's fields (§7.1, §9) and its own problems. Text fields are saved shortly after typing stops. Dates, times and a custom interval are checked as they are typed and applied on Enter or when the field is left; the precision, interval and existing-date choice apply when chosen. The event-wide existing-date choice is shown only when some photos have an existing date. Lowering the precision shortens the start date (`2009-06-14` → `2009-06`); raising it keeps the date for the user to complete.
- **Selected photo panel:** its problems, anchor (date and optional time; greyed out at Month, Year and Unknown precision, where "Remove anchor" still works), existing-date choice (for all selected photos that have an existing date), new date, archive file names, source files and existing date.
- **Suggestions:** while keywords or place names from other events are suggested under a field, ↓ and ↑ move through them, Enter uses the chosen one and Esc closes them; a click also uses one (the maintainer's request, 2026-12-03).
- **Status bar:** the photo counts, then the errors and warnings from the checks (§8.3, §10.1), in red while there are errors. The archive folder and its files are read in the background when an event opens, when its folder name changes, and on Refresh (F5).

### 12.2 Keyboard

| Key | Action |
|---|---|
| ← → ↑ ↓ | Move selection |
| Ctrl+← / Ctrl+→ | Move selected item(s) left / right |
| Home / End with Ctrl | Move selected to beginning / end |
| Delete | Exclude / restore |
| R / Shift+R / Ctrl+R | Rotate right / left / 180° (the back, while the large preview shows it) |
| Ctrl+A | Select all |
| A | Set selected item as anchor: it keeps its current calculated date (and time at Exact precision), which can then be changed in the selected-photo panel |
| Enter | Large preview (Enter or Esc closes it; ← → move between photos) |
| B / E | Show back / enhanced in large preview |
| Ctrl+Z / Ctrl+Y | Undo / redo (project edits) |

In the preview table, ↑ ↓ Home and End move through the rows in the table's order (with Shift to select a range), and ← → and the Ctrl keys that move photos do nothing: photos are moved only in the grid. The other keys work as in the grid.

A right-click on a photo that is not selected selects only that photo, then shows the menu; on a selected photo, the selection is kept (as in Explorer; the maintainer's decision, 2026-12-01). The menu opens only once the grid shows the new selection (the maintainer's request, 2026-12-02).

### 12.3 Thumbnails

- Generated in the background on a small pool of worker threads (at most four), as in RGView's loader: the visible thumbnails first, then the rest of the event, and the queue is dropped when another event is opened (the maintainer's decision, 2026-12-01; this replaces rayon). The embedded EXIF thumbnail is shown first if it is big enough, then the image is decoded and reduced to 256 pixels on its longer side.
- The file's own orientation tag is applied to thumbnails and previews; RGScan's rotation is applied on top.
- Cached in RGScan's cache folder (`%LOCALAPPDATA%\RGScan\cache` on Windows, or `<dir>/cache` with `RGSCAN_CONFIG_DIR`), keyed by path, size, modified time and orientation. The cache is limited to 1 GB; when it is over the limit, the oldest thumbnails are removed at start-up. The cache never writes beside the scans.
- Must stay responsive with 1,000 photos in one event.

## 13. Persistence

- **App settings:** OS config folder (`%APPDATA%\RGScan\settings.json` on Windows). Holds the roots, ExifTool path, defaults, template, front-version policy, creator/copyright and window layout.
- **For development and testing only:** if the environment variable `RGSCAN_CONFIG_DIR` is set, settings go in `<dir>/config`, the application log in `<dir>/logs` and the thumbnail cache in `<dir>/cache` instead, and the window title says so. Tests and manual test runs use it so they never touch the real settings.
- **Application log:** the log records why RGScan exits: the window closed, Close anyway, Quit in the first-run dialog, a renderer or event-loop error, or a panic (with its thread, location and backtrace, also written straight to `panic.log` in the log folder). An exit with no recorded reason is logged as such (the maintainer's request, 2026-12-02).
- **Project files:** `_RGScan\projects\<id>.rgscan.json`. Holds the source folder(s), a fingerprint of each folder (names and sizes, so a moved drive is recognised), order, exclusions, rotations, anchors, event fields, existing-date decisions, export state and schema version.
  - A project file is created at the first change to an event, not when the event is only opened. `<id>` is the folder name made safe for a file name plus a random suffix; the project is found by the source folder it records (relative to the scans root), not by its file name. An event with a project file is shown as *in progress*.
  - Photo items are known by their main file name. Items are never dropped because their files are missing: a missing item keeps its place, exclusion and rotation, is listed in a notice and shown in the grid as missing, and comes back as it was when its files reappear (the maintainer's decision, 2026-12-01). New files are added at the end.
  - If the event's scan folder or the scans root is unavailable, the project file is not changed at all (the maintainer's decision, 2026-12-01). Edits stay in memory while RGScan is open, with a notice, and are saved automatically as soon as the folder is reachable again: RGScan tries again every 5 seconds while any are unsaved, on Refresh (F5), at the next change and when the event is reopened. Closing RGScan while changes are unsaved asks first: "Changes to <event> haven't been saved because <reason>. Close anyway?" (the maintainer's decisions, 2026-12-01 and 2026-12-02).
  - A project file that cannot be read, or that was made by a newer RGScan, is left as it is.
  - Schema versions: 1 (0.3.0) holds the order, exclusions and rotations; 2 (0.4.0) adds the event fields, the date settings (precision, start date and time, interval, the event's existing-date decision), anchors and each photo's existing-date decision. A version 1 file is read with the event fields and date settings taken from the folder name and the settings, and is saved as version 2 at the next change; RGScan 0.3.0 then leaves it alone as made by a newer version. Version 3 (0.5.0) adds the last export: its folder, the plan fingerprint, the log file name, when it started and finished, whether it completed, how many files were written, and whether only the folder rename is left (Finish); and, once exported, the plan's fingerprint when the file was last saved, for the events list. Its fingerprint against the current plan gives the status: exported, changed since export, or unfinished (Resume or Finish).
  - Version 4 (0.6.0) lets an event take photos from several scan folders. The file records:
    - the event's **home folder**: the scan folder whose own event it is (none for an event made by moving photos);
    - each **source folder**, with its fingerprint;
    - the folder of each item that isn't in the home folder;
    - the home-folder items moved to other events (`taken`);
    - a move still being saved (`moving`).
  - Every photo item belongs to exactly one event. A folder's items belong to its home event unless they've been moved to another. Scans directly in the scans root belong to no event until moved to one. A scan in two events is an error in both.
  - Opening an event reads its home folder, leaving out the photos moved to other events, and the folder of each photo moved in, with only those photos. Each file is shown, checked and exported from its own folder. New scans in a folder go to its home event. A photo moved in whose file or folder is gone is kept, in its place, as missing.
  - Photos moved out of a folder's event that no event has (their event's project file was removed, for example) are a warning in the home event: "2 photos moved out of this folder's event are in no event now, so they would never be archived: …"
  - A move saves the receiving event first (with its `moving` record), then the giving one, then clears the record. If RGScan stops in between, or the giving event can't be saved, the move is finished at the next Refresh (and at start-up): the photos are taken out of the giving event if it still has them, and the record is cleared. If the giving event was a folder's own event with no project file yet, its project file is made then, without the moved photos.
  - A version 1 to 3 file is read as the home event of its folder. A version 4 file of a home event also keeps the home folder where RGScan 0.5.0 reads it, so 0.5.0 sees a project made by a newer version and leaves it alone.
  - Undo and redo cover the order, exclusions, rotations, anchors, existing-date decisions, precision, start date and time, and interval; each committed change is one step. The text fields (name, description, keywords, place) rely on their text boxes' own undo (the maintainer's decision, 2026-12-02).
- Settings and project files are UTF-8 JSON. A UTF-8 byte-order mark at the start (as some editors save) is accepted when reading; RGScan never writes one (the maintainer's request, 2026-12-02).
- Saves happen automatically after each change, atomically (write to a temporary file, then rename).

## 14. Architecture

Cargo workspace, following RGView's layout:

```
RGScan/
├── Cargo.toml                 (workspace; dist profile with LTO)
├── CLAUDE.md
├── CHANGELOG.md
├── LICENSE                    (GPL-3.0)
├── README.md
├── docs/  SPECIFICATION.md · ROADMAP.md
├── crates/
│   ├── rgscan-core/           (no GUI, no I/O except through traits)
│   │   ├── model.rs           PhotoItem, Event, Project, Settings
│   │   ├── grouping.rs        _a/_b grouping, natural sort
│   │   ├── folder_name.rs     folder-name parsing
│   │   ├── dating.rs          precision, anchors, intervals
│   │   ├── naming.rs          template, sanitising
│   │   ├── validate.rs        conflicts, issues
│   │   └── plan.rs            ExportPlan = list of exact actions
│   ├── rgscan-metadata/       ExifTool runner (stay_open), tag mapping, read/verify
│   ├── rgscan-files/          scanning, hashing, no-replace rename, free space, logs
│   └── rgscan-app/            GUI, thumbnails, workflow controller
├── tools/exiftool/            bundled ExifTool (Windows + Perl distribution)
├── tests/samples/             small generated JPEG/TIFF/PNG fixtures
└── .github/workflows/         build and test on Windows, Linux, macOS
```

Rules:
- `rgscan-core` decides *what* should happen and produces an `ExportPlan`. It is pure and fully unit-tested.
- The GUI never calculates dates, builds filenames, calls ExifTool or touches files directly.
- Suggested crates: the GUI crate RGView uses, `image`, `fast_image_resize`, `rayon`, `serde`/`serde_json`, `csv`, `sha2`, `jiff` (civil dates; chrono was dropped as unmaintained, RUSTSEC-2026-0543, the maintainer's decision, 2026-12-03), `directories`, `rfd`, `tracing`, `thiserror`/`anyhow`, `tempfile` (tests).
- Packaging and licence notices as in RGView: `cargo-packager`, `cargo-about`.

## 15. To confirm with real FastFoto scans (Phase 1)

Get a few sample batches (with backs and enhanced copies on) and confirm:
1. FastFoto's file naming and the `_a`/`_b` suffixes.
2. FastFoto's subfolder naming when the subject/date prompt is used.
3. What metadata FastFoto writes: is `DateTimeOriginal` set to the scan time, and what is the Orientation value?
4. Whether there is an embedded EXIF thumbnail (affects thumbnail speed).

## 16. Testing

**Unit (rgscan-core):**
- Dates: every interval option, custom interval, crossing hour/midnight/month end/29 Feb/year end, anchors, anchor-order errors, each precision.
- Folder names: every pattern in §6, odd separators, apostrophes and brackets.
- Grouping: front/_a/_b combinations, orphans, case variations, natural sort (`2` before `10`).
- Naming: template output, sanitising, reserved names, accents, long names, duplicates.
- Validation: each conflict type blocks export.

**Integration (using the bundled ExifTool and generated fixtures):**
- Export of JPEG, TIFF and PNG: tags verified, `ImageDataHash` unchanged, source bytes unchanged (SHA-256 before and after).
- Existing date: keep / replace / exclude.
- Destination already exists → stop, nothing written.
- Simulated failure partway through → temporary file removed, resume completes correctly.
- Paths with spaces, apostrophes and accents.
- Log contents and CSV opens with correct characters.

CI runs all tests on Windows, Linux and macOS.

## 17. Out of scope

Image editing of any kind (crop, straighten, enhance, restore), multi-photo scan splitting, RAW files, face recognition, automatic event detection, geocoding, direct digiKam database access, network/cloud features.

Pixel editing conflicts with the "keep each scan in its own format" decision for JPEGs. If it is ever wanted, it should be a separate output with its own spec.
