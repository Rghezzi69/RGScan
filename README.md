<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# RGScan

RGScan prepares scanned photographs for long-term archiving. For one event at a time, it helps
you review the scans, put them in order, give the event a name, date and description, write
that information into each photo's own metadata with ExifTool, and export renamed archive
copies. The original scans are never changed.

It is built for a family collection scanned with an Epson FastFoto FF-680W, but works with any
scanner that produces JPEG, TIFF or PNG files.

**Status:** in development (Phase 2 of the [roadmap](docs/ROADMAP.md)). See the
[specification](docs/SPECIFICATION.md) for what RGScan will do.

## Building

RGScan is written in Rust with the [Slint](https://slint.dev) UI toolkit.

```
cargo build --release -p rgscan-app
cargo test --workspace
```

The program is `target/release/rgscan` (`rgscan.exe` on Windows). It uses the ExifTool
bundled in `tools/exiftool/`. On macOS and Linux, that ExifTool needs the system `perl`.

To try RGScan without real scans, make a sample scans folder that imitates FastFoto's output
(the folder must be new or empty), then choose it as the scans root:

```
cargo run -p rgscan-samples -- "C:/RGScan samples/01 Scans"
```

Add `--large` to make a 1,000-photo event as well, for checking that a large event stays
responsive, and `--loose` to put 6 loose scans directly in the scans root.

To keep a test run away from your real settings, set `RGSCAN_CONFIG_DIR` to a scratch folder
first (shown here in PowerShell). RGScan then keeps its settings and log there, and says so in
the window title:

```
$env:RGSCAN_CONFIG_DIR = "C:/RGScan samples/config"
.\target\release\rgscan.exe
```

## Licence

RGScan is free software under the GNU General Public License, version 3 or later
(GPL-3.0-or-later). See [LICENSE](LICENSE). Copyright © 2026 the RGScan authors.

RGScan bundles [ExifTool](https://exiftool.org) by Phil Harvey, which is distributed under the
same terms as Perl itself; see `tools/exiftool/README.md`.
