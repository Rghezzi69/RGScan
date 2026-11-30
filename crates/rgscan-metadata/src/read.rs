// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads the existing metadata of a scan folder's images in one ExifTool command
//! (SPECIFICATION §11): `-json -n`, with the files listed one per line on standard input, so
//! there is no limit on how many there are. Reading never changes a file.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use rgscan_core::scan_metadata::ScanMetadata;
use serde_json::Value;

use crate::error::Error;
use crate::runner::{ExifTool, command_timeout};

/// The tags RGScan reads. With `-G0`, ExifTool names them `EXIF:…`, `XMP:…`, `IPTC:…`.
const TAGS: &[&str] = &[
    "-EXIF:DateTimeOriginal",
    "-EXIF:CreateDate",
    "-XMP-exif:DateTimeOriginal",
    "-XMP-photoshop:DateCreated",
    "-IPTC:DateCreated",
    "-IPTC:TimeCreated",
    "-EXIF:Orientation",
    "-ImageWidth",
    "-ImageHeight",
    "-EXIF:ThumbnailLength",
    "-Make",
    "-Model",
    "-Software",
    "-File:FileType",
    "-ExifTool:Error",
    "-ExifTool:Warning",
];

/// What one read found.
#[derive(Debug, Clone, Default)]
pub struct FolderMetadata {
    /// Metadata for each file ExifTool could read, by the path it was given.
    pub files: HashMap<PathBuf, ScanMetadata>,
    /// What ExifTool reported on its error output, if anything.
    pub errors: String,
}

/// Reads the metadata of `files` (absolute paths) in one command.
pub fn read_metadata(tool: &mut ExifTool, files: &[PathBuf]) -> Result<FolderMetadata, Error> {
    if files.is_empty() {
        return Ok(FolderMetadata::default());
    }
    let mut args: Vec<OsString> =
        ["-json", "-n", "-G0", "-fast", "-q"].iter().chain(TAGS).map(OsString::from).collect();
    for f in files {
        // A relative name starting with `-` would be read as an option.
        if f.is_absolute() {
            args.push(f.clone().into_os_string());
        } else {
            args.push(Path::new(".").join(f).into_os_string());
        }
    }
    let out = tool.execute(&args, command_timeout(files.len()))?;
    let by_key: HashMap<String, &PathBuf> = files.iter().map(|f| (key(f), f)).collect();
    let mut result = FolderMetadata { errors: out.stderr.trim().to_string(), ..Default::default() };
    if out.stdout.trim().is_empty() {
        return Ok(result);
    }
    let parsed: Vec<serde_json::Map<String, Value>> =
        serde_json::from_str(&out.stdout).map_err(|e| Error::BadOutput(e.to_string()))?;
    for object in parsed {
        let Some(source) = object.get("SourceFile").and_then(Value::as_str) else { continue };
        let Some(path) = by_key.get(&key(Path::new(source))) else {
            tracing::warn!("ExifTool returned a file that was not asked for: {source}");
            continue;
        };
        result.files.insert((*path).clone(), to_metadata(&object));
    }
    Ok(result)
}

/// Paths compared the way ExifTool echoes them (it may turn `\` into `/`).
fn key(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text.strip_prefix("./").or_else(|| text.strip_prefix(".\\")).unwrap_or(&text);
    text.replace('\\', "/")
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn to_metadata(object: &serde_json::Map<String, Value>) -> ScanMetadata {
    let mut m = ScanMetadata::default();
    for (name, value) in object {
        let Some((group, tag)) = name.split_once(':') else { continue };
        let Some(v) = text(value) else { continue };
        let number = || v.trim().parse::<u64>().ok();
        match (group, tag) {
            ("EXIF", "DateTimeOriginal") => m.exif_date_time_original = Some(v),
            ("EXIF", "CreateDate") => m.exif_create_date = Some(v),
            ("XMP", "DateTimeOriginal") => m.xmp_date_time_original = Some(v),
            ("XMP", "DateCreated") => m.xmp_date_created = Some(v),
            ("IPTC", "DateCreated") => m.iptc_date_created = Some(v),
            ("IPTC", "TimeCreated") => m.iptc_time_created = Some(v),
            ("EXIF", "Orientation") => m.orientation = number().and_then(|n| n.try_into().ok()),
            ("EXIF", "ThumbnailLength") => m.thumbnail_length = number(),
            (_, "ImageWidth") => m.width = m.width.or(number().and_then(|n| n.try_into().ok())),
            (_, "ImageHeight") => m.height = m.height.or(number().and_then(|n| n.try_into().ok())),
            (_, "Make") => m.make = m.make.or(Some(v)),
            (_, "Model") => m.model = m.model.or(Some(v)),
            (_, "Software") => m.software = m.software.or(Some(v)),
            ("File", "FileType") => m.file_type = Some(v),
            ("ExifTool", "Error") => m.error = Some(v),
            ("ExifTool", "Warning") => m.warning = Some(v),
            _ => {}
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::tests::start;
    use std::time::Duration;

    const T: Duration = Duration::from_secs(30);

    /// A real 1×1 JPEG.
    fn jpeg() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(1, 1, image::Rgb([200, 120, 40]))
            .write_to(&mut out, image::ImageFormat::Jpeg)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn reads_every_date_tag_in_one_command() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("Grandma's Été 0001.jpg");
        let b = dir.path().join("0002.jpg");
        let c = dir.path().join("0003.jpg");
        for f in [&a, &b, &c] {
            std::fs::write(f, jpeg()).unwrap();
        }
        let mut tool = start();
        // Test setup only: give the fixtures some metadata.
        let set = |tool: &mut ExifTool, args: &[&str], file: &Path| {
            let mut v: Vec<OsString> = vec!["-overwrite_original".into()];
            v.extend(args.iter().map(OsString::from));
            v.push(file.as_os_str().into());
            let out = tool.execute(&v, T).unwrap();
            assert!(out.stdout.contains("1 image files updated"), "{out:?}");
        };
        set(
            &mut tool,
            &[
                "-EXIF:DateTimeOriginal=1987:12:25 09:30:00",
                "-EXIF:Orientation#=6",
                "-EXIF:CreateDate=2026:11:28 14:03:12",
            ],
            &a,
        );
        set(
            &mut tool,
            &[
                "-XMP-photoshop:DateCreated=2009:06",
                "-XMP-exif:DateTimeOriginal=2009:06:14 12:01:00",
            ],
            &b,
        );
        set(&mut tool, &["-IPTC:DateCreated=2001:02:03", "-IPTC:TimeCreated=04:05:06+10:00"], &c);

        let missing = dir.path().join("gone.jpg");
        let r =
            read_metadata(&mut tool, &[a.clone(), b.clone(), c.clone(), missing.clone()]).unwrap();
        assert_eq!(r.files.len(), 3);
        assert!(r.errors.contains("not found"), "{}", r.errors);

        let ma = &r.files[&a];
        assert_eq!(ma.exif_date_time_original.as_deref(), Some("1987:12:25 09:30:00"));
        assert_eq!(ma.exif_create_date.as_deref(), Some("2026:11:28 14:03:12"));
        assert_eq!(ma.orientation, Some(6));
        assert_eq!((ma.width, ma.height), (Some(1), Some(1)));
        assert_eq!(
            ma.existing_date().unwrap().to_string(),
            "1987-12-25 09:30:00 (EXIF:DateTimeOriginal)"
        );

        let mb = &r.files[&b];
        assert_eq!(mb.xmp_date_created.as_deref(), Some("2009:06"));
        assert_eq!(mb.xmp_date_time_original.as_deref(), Some("2009:06:14 12:01:00"));
        assert_eq!(
            mb.existing_date().unwrap().to_string(),
            "2009-06-14 12:01:00 (XMP-exif:DateTimeOriginal)"
        );

        let mc = &r.files[&c];
        assert_eq!(
            mc.existing_date().unwrap().to_string(),
            "2001-02-03 04:05:06 +10:00 (IPTC:DateCreated + TimeCreated)"
        );
    }

    #[test]
    fn a_file_that_is_not_an_image_has_a_problem() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("broken.jpg");
        std::fs::write(&f, b"not a jpeg").unwrap();
        let mut tool = start();
        let r = read_metadata(&mut tool, std::slice::from_ref(&f)).unwrap();
        assert!(!r.files[&f].problems().is_empty(), "{r:?}");
    }

    #[test]
    fn nothing_to_read() {
        let mut tool = start();
        assert!(read_metadata(&mut tool, &[]).unwrap().files.is_empty());
    }
}
