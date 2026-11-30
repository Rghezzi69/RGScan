<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Bundled ExifTool

ExifTool by Phil Harvey, <https://exiftool.org>. ExifTool is free software; you can
redistribute it and/or modify it under the same terms as Perl itself (the Perl Artistic
Licence or the GPL). See `perl/README` and `windows/exiftool_files/LICENSE`.

**Version:** 13.64 (see `VERSION`; RGScan's tests check that the bundled copy reports it).
**Downloaded:** 30 November 2026.

| Folder | Package | Source | SHA-256 (matches exiftool.org's `checksums-13.64.txt`) |
|---|---|---|---|
| `windows/` | Official Windows 64-bit package, `exiftool-13.64_64.zip` | exiftool.org → SourceForge (`https://sourceforge.net/projects/exiftool/files/exiftool-13.64_64.zip/download`) | `72c29c44d1e860eebcaefa71692d979af9858fe9a6d7d791a5e7f1dac77804af` |
| `perl/` | Image-ExifTool Perl distribution, `Image-ExifTool-13.64.tar.gz` | exiftool.org → SourceForge (`https://sourceforge.net/projects/exiftool/files/Image-ExifTool-13.64.tar.gz/download`) | `dcb9f6be1f6705ee826a92d1522e3fec1d0b3749cdc061b03c46873d5fe204fc` |

exiftool.org links to SourceForge for the downloads; the checksums are published on exiftool.org.

## What was kept

- `windows/`: the whole zip, unchanged, except that `exiftool(-k).exe` is renamed to
  `exiftool.exe` (the official instructions for command-line use; with `(-k)` in its name
  it waits for a key press before exiting). `exiftool_files/` must stay beside it.
- `perl/`: the `exiftool` script, `lib/` and `README` from the distribution. The tests (`t/`),
  HTML documentation, `Changes` and build files are left out.

## Updating

1. Download both packages via <https://exiftool.org> and check them against its checksums file.
2. Replace `windows/` and `perl/` as described above, and update `VERSION`, this file and
   CHANGELOG.md.
3. Run `cargo test --workspace`.
