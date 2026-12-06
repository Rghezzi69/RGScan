// SPDX-License-Identifier: GPL-3.0-or-later
//! Makes a sample scans root that mimics FastFoto's output, for testing RGScan before real
//! scans are available (ROADMAP Phase 1).
//!
//! What it copies from FastFoto is a guess until it is checked against real scans
//! (SPECIFICATION §15): file names `FastFoto_0001.jpg`, an enhanced copy `…_a.jpg` and a
//! back `…_b.jpg`. One folder has `DateTimeOriginal` set to a scan time, in case FastFoto does
//! that. The folder also has cases FastFoto would not make (an orphan back, two files with one
//! name, TIFF and PNG, `IMG_2`/`IMG_10`, other files), to test how RGScan handles them.
//!
//! This is a development tool. It only writes into a folder that is new or empty, and the
//! metadata is written through `rgscan-metadata`, the only crate that runs ExifTool.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use image::{ImageFormat, Rgb, RgbImage};
use rgscan_metadata::{ExifTool, bundled_dirs, locate};

/// Picture size: `Full` for trying the app (6×4" at 300 dpi), `Tiny` for tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Full,
    Tiny,
}

impl Size {
    fn pixels(self) -> (u32, u32) {
        match self {
            Size::Full => (1800, 1200),
            Size::Tiny => (48, 32),
        }
    }
}

/// What kind of scan to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Front,
    Enhanced,
    Back,
}

/// One file to make: name, side, the number drawn on it, and ExifTool tag assignments.
struct Sample {
    name: String,
    side: Side,
    number: u32,
    tags: Vec<String>,
}

fn sample(name: impl Into<String>, number: u32) -> Sample {
    let name = name.into();
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s).to_ascii_lowercase();
    let side = if stem.ends_with("_a") {
        Side::Enhanced
    } else if stem.ends_with("_b") {
        Side::Back
    } else {
        Side::Front
    };
    Sample { name, side, number, tags: Vec::new() }
}

fn tagged(name: &str, number: u32, tags: &[&str]) -> Sample {
    let mut s = sample(name, number);
    s.tags = tags.iter().map(|t| t.to_string()).collect();
    s
}

/// `FastFoto_0001.jpg`, `FastFoto_0001_a.jpg`, `FastFoto_0001_b.jpg` as asked.
fn fastfoto(n: u32, enhanced: bool, back: bool, ext: &str) -> Vec<Sample> {
    let mut v = vec![sample(format!("FastFoto_{n:04}.{ext}"), n)];
    if enhanced {
        v.push(sample(format!("FastFoto_{n:04}_a.{ext}"), n));
    }
    if back {
        v.push(sample(format!("FastFoto_{n:04}_b.{ext}"), n));
    }
    v
}

/// The folders and files of the sample library.
fn library() -> Vec<(&'static str, Vec<Sample>)> {
    let birthday = (1..=12).flat_map(|n| fastfoto(n, true, n == 3 || n == 7, "jpg")).collect();

    let mut holiday: Vec<Sample> = Vec::new();
    for n in 1..=15 {
        match n {
            // An orphan back: its front is missing.
            9 => holiday.push(sample("FastFoto_0009_b.jpg", 9)),
            // Upper-case extension on the front only.
            11 => {
                holiday.push(sample("FastFoto_0011.JPG", 11));
                holiday.push(sample("FastFoto_0011_b.jpg", 11));
            }
            1 => holiday.push(tagged(
                "FastFoto_0001.jpg",
                1,
                &["-XMP-photoshop:DateCreated=2009:06"],
            )),
            4 => holiday.push(tagged("FastFoto_0004.jpg", 4, &["-EXIF:Orientation#=6"])),
            5 => holiday.push(tagged(
                "FastFoto_0005.jpg",
                5,
                &["-IPTC:DateCreated=2009:06:20", "-IPTC:TimeCreated=15:30:00+10:00"],
            )),
            _ => holiday.extend(fastfoto(n, false, n == 2, "jpg")),
        }
    }

    let mut christmas: Vec<Sample> = Vec::new();
    christmas.extend(fastfoto(1, false, false, "tif"));
    christmas.extend(fastfoto(2, false, true, "tif"));
    christmas.extend(fastfoto(3, false, false, "tif"));
    christmas.extend(fastfoto(4, false, false, "png"));
    christmas.extend(fastfoto(5, false, true, "png"));

    let mut grandma: Vec<Sample> =
        (1..=6).flat_map(|n| fastfoto(n, false, n == 1, "jpg")).collect();
    // Two files with the same name: RGScan keeps them apart and warns.
    grandma.push(sample("FastFoto_0006.tif", 6));

    let mut noumea: Vec<Sample> = (1..=4).flat_map(|n| fastfoto(n, true, n == 2, "jpg")).collect();
    noumea.push(sample("Café du Port.jpg", 5));

    // In case FastFoto stores the scan time as the capture date (SPECIFICATION §7.3).
    let school = (1..=8)
        .map(|n| {
            let seconds = 3 * 60 + 12 + n * 9;
            let t = format!("2026:11:28 14:{:02}:{:02}", seconds / 60, seconds % 60);
            let mut s = sample(format!("FastFoto_{n:04}.jpg"), n);
            s.tags = vec![format!("-EXIF:DateTimeOriginal={t}"), format!("-EXIF:CreateDate={t}")];
            s
        })
        .collect();

    let numbering = ["IMG_1.jpg", "IMG_2.jpg", "img_3.jpg", "IMG_10.jpg", "IMG_10_b.jpg"]
        .iter()
        .enumerate()
        .map(|(i, n)| sample(*n, i as u32 + 1))
        .collect();

    vec![
        ("2010-08-21 Emma 5th Birthday", birthday),
        ("2009-06 Queensland Holiday", holiday),
        ("1987 Christmas", christmas),
        ("Grandma's 80th", grandma),
        ("2003-01 Été à Nouméa", noumea),
        ("2005 School Photos", school),
        ("IMG numbering", numbering),
        ("2011-02-29 Not a date", fastfoto(1, false, false, "jpg")),
        ("2012-03_Beach - Day 1", (1..=3).flat_map(|n| fastfoto(n, false, false, "jpg")).collect()),
        ("2013 Empty", Vec::new()),
    ]
}

/// Files that are not scans, in `Grandma's 80th`.
const OTHER_FILES: &[(&str, &[u8])] = &[
    ("Thumbs.db", b"\xD0\xCF\x11\xE0 not really a thumbnail cache"),
    ("desktop.ini", b"[.ShellClassInfo]\r\n"),
    ("notes.txt", b"Grandma's 80th, at the bowls club.\n"),
];

const README: &str = "\
RGScan sample scans
===================

Made by `cargo run -p rgscan-samples`. These pictures imitate a FastFoto scanner's output so
RGScan can be tried before real scans are available. What they copy from FastFoto is a guess,
to be checked against real scans:

- file names FastFoto_0001.jpg, with the enhanced copy FastFoto_0001_a.jpg and the back
  FastFoto_0001_b.jpg;
- \"2005 School Photos\" has DateTimeOriginal set to a scan time (28 Nov 2026), in case
  FastFoto does that.

Some folders hold things FastFoto would not make, to test RGScan: an orphan back
(Queensland Holiday 0009), an upper-case .JPG, a .tif with the same name as a .jpg
(Grandma's 80th 0006), other files and a subfolder, TIFF and PNG scans, IMG_2 / IMG_10
numbering, a folder name with an impossible date, and an empty folder.
";

/// What was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub folders: usize,
    pub files: usize,
}

/// Makes the sample library in `root`, which must not exist yet or be empty.
pub fn make_library(root: &Path, size: Size) -> Result<Made, String> {
    if root.exists() {
        let mut entries = fs::read_dir(root).map_err(|e| format!("{}: {e}", root.display()))?;
        if entries.next().is_some() {
            return Err(format!("{} is not empty. Choose a new or empty folder.", root.display()));
        }
    }
    let io = |p: &Path, e: io::Error| format!("{}: {e}", p.display());
    fs::create_dir_all(root).map_err(|e| io(root, e))?;
    fs::write(root.join("About these samples.txt"), README).map_err(|e| io(root, e))?;

    let mut tagged: Vec<(PathBuf, Vec<String>)> = Vec::new();
    let mut made = Made { folders: 0, files: 0 };
    for (event, (folder, samples)) in library().into_iter().enumerate() {
        let dir = root.join(folder);
        fs::create_dir(&dir).map_err(|e| io(&dir, e))?;
        made.folders += 1;
        for s in samples {
            let path = dir.join(&s.name);
            let picture = draw(size, event as u32, s.number, s.side);
            let format = ImageFormat::from_path(&path).map_err(|e| format!("{}: {e}", s.name))?;
            picture
                .save_with_format(&path, format)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            made.files += 1;
            if !s.tags.is_empty() {
                tagged.push((path, s.tags));
            }
        }
        if folder == "Grandma's 80th" {
            for (name, bytes) in OTHER_FILES {
                fs::write(dir.join(name), bytes).map_err(|e| io(&dir, e))?;
                made.files += 1;
            }
            let extras = dir.join("Extras");
            fs::create_dir(&extras).map_err(|e| io(&extras, e))?;
            let inside = extras.join("FastFoto_0099.jpg");
            draw(size, event as u32, 99, Side::Front)
                .save(&inside)
                .map_err(|e| io(&inside, io::Error::other(e)))?;
            made.files += 1;
        }
    }

    if !tagged.is_empty() {
        write_tags(&tagged)?;
    }
    Ok(made)
}

/// The folder made by [`make_large_event`].
pub const LARGE_EVENT: &str = "2015-12 Large Event";

/// Adds a scan folder with `count` photos (a back on every tenth) to `root`, for checking that
/// a large event stays responsive. The folder must not exist yet.
pub fn make_large_event(root: &Path, count: u32, size: Size) -> Result<Made, String> {
    let dir = root.join(LARGE_EVENT);
    if dir.exists() {
        return Err(format!("{} already exists.", dir.display()));
    }
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut made = Made { folders: 1, files: 0 };
    for n in 1..=count {
        let front = dir.join(format!("FastFoto_{n:04}.jpg"));
        draw(size, 20, n, Side::Front)
            .save(&front)
            .map_err(|e| format!("{}: {e}", front.display()))?;
        made.files += 1;
        if n % 10 == 0 {
            let back = dir.join(format!("FastFoto_{n:04}_b.jpg"));
            draw(size, 20, n, Side::Back)
                .save(&back)
                .map_err(|e| format!("{}: {e}", back.display()))?;
            made.files += 1;
        }
    }
    Ok(made)
}

/// Puts `count` loose scans directly in the scans root (`FastFoto_0101.jpg` …, a back with the
/// first), as when a batch was scanned without a subject prompt (ROADMAP Phase 5d).
pub fn make_loose_scans(root: &Path, count: u32, size: Size) -> Result<Made, String> {
    let mut made = Made { folders: 0, files: 0 };
    for n in 101..101 + count {
        for (side, suffix) in [(Side::Front, ""), (Side::Back, "_b")] {
            if side == Side::Back && n != 101 {
                continue;
            }
            let path = root.join(format!("FastFoto_{n:04}{suffix}.jpg"));
            if path.exists() {
                return Err(format!("{} already exists.", path.display()));
            }
            draw(size, 30, n, side).save(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            made.files += 1;
        }
    }
    Ok(made)
}

fn write_tags(files: &[(PathBuf, Vec<String>)]) -> Result<(), String> {
    let cmd = locate(None, &bundled_dirs()).map_err(|e| e.to_string())?;
    let mut tool = ExifTool::start(&cmd).map_err(|e| e.to_string())?;
    for (path, tags) in files {
        let mut args: Vec<OsString> = vec!["-overwrite_original".into()];
        args.extend(tags.iter().map(OsString::from));
        args.push(path.clone().into_os_string());
        let out = tool.execute(&args, Duration::from_secs(30)).map_err(|e| e.to_string())?;
        if !out.stdout.contains("1 image files updated") {
            return Err(format!("{}: {}{}", path.display(), out.stdout, out.stderr));
        }
    }
    tool.close();
    Ok(())
}

/// A picture with its number in large digits. Fronts are coloured, enhanced copies are
/// brighter, and backs look like paper with lines of "writing".
fn draw(size: Size, event: u32, number: u32, side: Side) -> RgbImage {
    let (w, h) = size.pixels();
    let hue = (event * 67 + number * 23) % 360;
    let (r, g, b) = hsv(hue as f32, 0.45, 0.70);
    let mut img = RgbImage::from_fn(w, h, |x, y| match side {
        Side::Back => Rgb([238, 234, 222]),
        _ => {
            // A gentle diagonal shade, so the picture is not flat.
            let t = (x + y) as f32 / (w + h) as f32;
            let k = 0.75 + 0.35 * t;
            let boost = if side == Side::Enhanced { 1.18 } else { 1.0 };
            let c = |v: u8| ((v as f32) * k * boost).min(255.0) as u8;
            Rgb([c(r), c(g), c(b)])
        }
    });
    if side == Side::Back {
        // Lines of "handwriting".
        let ink = Rgb([70, 80, 120]);
        for line in 0..4 {
            let y0 = h * (5 + line * 2) / 14;
            let len = w * (6 - line) / 8;
            for x in w / 10..(w / 10 + len).min(w) {
                let wobble = ((x as f32 / (w as f32 / 40.0)).sin() * (h as f32 / 120.0)) as i64;
                let y = (y0 as i64 + wobble).clamp(0, h as i64 - 1) as u32;
                for dy in 0..(h / 200).max(1) {
                    if y + dy < h {
                        img.put_pixel(x, y + dy, ink);
                    }
                }
            }
        }
    }
    let ink = if side == Side::Back { Rgb([70, 80, 120]) } else { Rgb([255, 255, 255]) };
    draw_number(&mut img, number, ink, side == Side::Back);
    img
}

fn hsv(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to = |v: f32| ((v + m) * 255.0) as u8;
    (to(r), to(g), to(b))
}

/// 3×5 pixel digits.
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// The number in the middle (on a back, in the corner, smaller, as if pencilled).
fn draw_number(img: &mut RgbImage, number: u32, ink: Rgb<u8>, corner: bool) {
    let (w, h) = img.dimensions();
    let text = format!("{number:04}");
    let cell = if corner { (h / 40).max(1) } else { (h / 12).max(1) };
    let text_w = cell * (4 * text.len() as u32 - 1);
    let (x0, y0) = if corner {
        (w.saturating_sub(text_w + w / 20), h / 20)
    } else {
        ((w.saturating_sub(text_w)) / 2, (h.saturating_sub(cell * 5)) / 2)
    };
    for (i, ch) in text.chars().enumerate() {
        let glyph = DIGITS[ch.to_digit(10).unwrap_or(0) as usize];
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) == 0 {
                    continue;
                }
                let px = x0 + (i as u32 * 4 + col) * cell;
                let py = y0 + row as u32 * cell;
                for y in py..(py + cell).min(h) {
                    for x in px..(px + cell).min(w) {
                        img.put_pixel(x, y, ink);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_loose_scans_in_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let made = make_loose_scans(dir.path(), 3, Size::Tiny).unwrap();
        assert_eq!(made, Made { folders: 0, files: 4 });
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["FastFoto_0101.jpg", "FastFoto_0101_b.jpg", "FastFoto_0102.jpg", "FastFoto_0103.jpg"]
        );
        assert!(make_loose_scans(dir.path(), 1, Size::Tiny).is_err(), "never overwrites");
    }

    #[test]
    fn refuses_a_folder_that_is_not_empty() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("something.jpg"), b"x").unwrap();
        let r = make_library(dir.path(), Size::Tiny);
        assert!(r.unwrap_err().contains("not empty"));
        assert_eq!(fs::read(dir.path().join("something.jpg")).unwrap(), b"x");
    }

    #[test]
    fn makes_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("01 Scans");
        let made = make_library(&root, Size::Tiny).unwrap();
        assert_eq!(made.folders, 10);
        let birthday = root.join("2010-08-21 Emma 5th Birthday");
        assert!(birthday.join("FastFoto_0001_a.jpg").is_file());
        assert!(birthday.join("FastFoto_0003_b.jpg").is_file());
        assert!(!birthday.join("FastFoto_0002_b.jpg").exists());
        let img = image::open(root.join("1987 Christmas").join("FastFoto_0002_b.tif")).unwrap();
        assert_eq!((img.width(), img.height()), Size::Tiny.pixels());
        assert!(root.join("2013 Empty").is_dir());
    }
}
