<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# RGScan

RGScan prepares scanned photographs for long-term archiving. For one event at a time, it helps
you review the scans, put them in order, give the event a name, date and description, write
that information into each photo's own metadata with ExifTool, and export renamed archive
copies. The original scans are never changed.

It is built for a family collection scanned with an Epson FastFoto FF-680W, but works with any
scanner that produces JPEG, TIFF or PNG files.

**Status:** in development (Phase 0 of the [roadmap](docs/ROADMAP.md)). See the
[specification](docs/SPECIFICATION.md) for what RGScan will do.

## Building

RGScan is written in Rust with the [Slint](https://slint.dev) UI toolkit.

```
cargo build --release -p rgscan-app
cargo test --workspace
```

The program is `target/release/rgscan` (`rgscan.exe` on Windows). It uses the ExifTool
bundled in `tools/exiftool/`. On macOS and Linux, that ExifTool needs the system `perl`.

## Licence

RGScan is free software under the GNU General Public License, version 3 or later
(GPL-3.0-or-later). See [LICENSE](LICENSE). Copyright © 2026 the RGScan authors.

RGScan bundles [ExifTool](https://exiftool.org) by Phil Harvey, which is distributed under the
same terms as Perl itself; see `tools/exiftool/README.md`.
