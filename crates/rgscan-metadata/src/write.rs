// SPDX-License-Identifier: GPL-3.0-or-later
//! Writing an archive copy and checking it (SPECIFICATION §10.2 steps 1, 3 and 4).
//!
//! ExifTool always writes a new file with `-o`; the scan is only read. The command is built
//! here and nowhere else, and is refused (nothing runs) if:
//! - the output is not one of RGScan's temporary files (`*.rgscan-tmp.<ext>`), is the
//!   source itself, or is under the scans root (the scans guard);
//! - a tag name is not a plain `Group:Name`, so no value can smuggle in an option.
//!
//! Options such as `-overwrite_original` or `-tagsFromFile` cannot appear: the argument list
//! is fixed here, and tag names are checked.
//!
//! Values are passed with ExifTool's `-ec` escapes, so line breaks travel as `\n` and an
//! argument never holds a line break; ExifTool decodes them when writing.

use std::collections::HashMap;
use std::path::Path;

use jiff::civil::DateTime;
use rgscan_core::naming::TEMP_MARK;
use rgscan_core::plan::{FilePlan, TagValue};
use rgscan_files::ScansGuard;
use serde_json::Value;

use crate::error::Error;
use crate::runner::{ExifTool, command_timeout};

/// Why a write command was not built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("the output is the scan itself: {0}")]
    SameAsSource(String),
    #[error("the output is not one of RGScan's temporary files: {0}")]
    NotTemporary(String),
    #[error("{0}")]
    InScans(String),
    #[error("not a tag name: {0:?}")]
    BadTag(String),
    #[error("the paths must be absolute: {0}")]
    NotAbsolute(String),
}

/// One archive copy to write.
#[derive(Debug, Clone)]
pub struct WriteRequest<'a> {
    pub source: &'a Path,
    /// `<…>.rgscan-tmp.<ext>` in the export's incomplete folder.
    pub output: &'a Path,
    pub tags: &'a [TagValue],
    pub file_date: Option<DateTime>,
    pub iptc_iim: bool,
}

/// Escapes a value for `-ec`: backslash, and every control character.
pub fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str(r"\\"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c if c.is_control() && (c as u32) < 0x100 => {
                out.push_str(&format!(r"\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out
}

fn plain_tag(tag: &str) -> bool {
    !tag.is_empty()
        && !tag.starts_with('-')
        && tag.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_'))
}

/// ExifTool's own date form: `2009:06:14 12:01:00`, `2009:06` or `2009`.
pub fn exiftool_date(value: &str) -> String {
    let value = value.trim().replacen('T', " ", 1);
    let (date, rest) = value.split_at(value.find(' ').unwrap_or(value.len()));
    format!("{}{rest}", date.replace('-', ":"))
}

fn is_date_tag(tag: &str) -> bool {
    rgscan_core::plan::DATE_TAGS.contains(&tag)
}

/// The file date form for `FileModifyDate`.
fn file_date_value(d: DateTime) -> String {
    d.strftime("%Y:%m:%d %H:%M:%S").to_string()
}

/// Builds the arguments of a write command, or refuses.
pub fn write_args(req: &WriteRequest, guard: &ScansGuard) -> Result<Vec<String>, Refused> {
    let show = |p: &Path| p.display().to_string();
    for p in [req.source, req.output] {
        if !p.is_absolute() {
            return Err(Refused::NotAbsolute(show(p)));
        }
    }
    let name = req.output.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let marked = name.rsplit_once('.').is_some_and(|(stem, _)| stem.ends_with(TEMP_MARK));
    if !marked {
        return Err(Refused::NotTemporary(show(req.output)));
    }
    let same = std::path::absolute(req.source).ok() == std::path::absolute(req.output).ok();
    if same {
        return Err(Refused::SameAsSource(show(req.output)));
    }
    guard.check(req.output).map_err(|e| Refused::InScans(e.to_string()))?;

    let mut args: Vec<String> =
        ["-api", "WindowsLongPath=1", "-ec"].iter().map(|s| s.to_string()).collect();
    if req.iptc_iim {
        args.extend(["-charset".into(), "iptc=UTF8".into(), "-IPTC:CodedCharacterSet=UTF8".into()]);
    }
    for t in req.tags {
        if !plain_tag(t.tag) {
            return Err(Refused::BadTag(t.tag.to_string()));
        }
        let value = if is_date_tag(t.tag) { exiftool_date(&t.value) } else { t.value.clone() };
        args.push(format!("-{}#={}", t.tag, escape(&value)));
    }
    if let Some(d) = req.file_date {
        args.push(format!("-FileModifyDate={}", file_date_value(d)));
        if cfg!(any(windows, target_os = "macos")) {
            args.push(format!("-FileCreateDate={}", file_date_value(d)));
        }
    }
    args.extend(["-o".into(), show(req.output), show(req.source)]);
    Ok(args)
}

/// Why writing a copy failed.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error("RGScan refused to run this ExifTool command: {0}")]
    Refused(#[from] Refused),
    #[error(transparent)]
    ExifTool(#[from] Error),
    #[error("ExifTool did not write the copy: {0}")]
    NotWritten(String),
}

/// Writes the copy with ExifTool. The scan is only read.
pub fn write_copy(
    tool: &mut ExifTool,
    req: &WriteRequest,
    guard: &ScansGuard,
) -> Result<(), WriteError> {
    let args = write_args(req, guard)?;
    let out = tool.execute(&args, command_timeout(1))?;
    let written = out.stdout.contains("1 image files created");
    let errors: Vec<&str> =
        out.stderr.lines().filter(|l| l.trim_start().starts_with("Error")).collect();
    if !written || !errors.is_empty() {
        let said = [out.stderr.trim(), out.stdout.trim()].join(" ").trim().to_string();
        return Err(WriteError::NotWritten(said));
    }
    Ok(())
}

/// What a file holds, for checking: the tags asked for (as `Group:Name`, one value or a
/// list), its image data hash and its modified date.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadBack {
    pub values: HashMap<String, Vec<String>>,
    pub image_data_hash: Option<String>,
    pub file_modify_date: Option<String>,
}

fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::Array(items) => items.iter().flat_map(strings).collect(),
        Value::String(s) => vec![s.clone()],
        Value::Null => Vec::new(),
        other => vec![other.to_string()],
    }
}

/// Reads `tags` (as `Group:Name`), the image data hash (SHA-256 of the image data only) and
/// the modified date of `path`. Reading never changes the file.
pub fn read_back(tool: &mut ExifTool, path: &Path, tags: &[&str]) -> Result<ReadBack, Error> {
    let mut args: Vec<String> = [
        "-json",
        "-n",
        "-G0:1",
        "-api",
        "ImageHashType=SHA256",
        "-api",
        "WindowsLongPath=1",
        "-ImageDataHash",
        "-FileModifyDate",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut wanted: Vec<&str> = tags.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    for t in &wanted {
        if plain_tag(t) {
            args.push(format!("-{t}"));
        }
    }
    args.push(path.display().to_string());
    let out = tool.execute(&args, command_timeout(1))?;
    let parsed: Vec<serde_json::Map<String, Value>> = serde_json::from_str(&out.stdout)
        .map_err(|e| Error::BadOutput(format!("{e}: {}", out.stderr.trim())))?;
    let Some(object) = parsed.into_iter().next() else {
        return Err(Error::BadOutput(format!("nothing read from {}", path.display())));
    };
    let mut back = ReadBack::default();
    for (key, value) in &object {
        // `Family0:Family1:Name`.
        let mut parts = key.rsplitn(2, ':');
        let (Some(name), groups) = (parts.next(), parts.next().unwrap_or("")) else { continue };
        match name {
            "ImageDataHash" => back.image_data_hash = strings(value).into_iter().next(),
            "FileModifyDate" => back.file_modify_date = strings(value).into_iter().next(),
            _ => {}
        }
        for t in &wanted {
            let (group, tag_name) = t.split_once(':').unwrap_or(("", t));
            if tag_name == name && groups.split(':').any(|g| g == group) {
                back.values.entry(t.to_string()).or_default().extend(strings(value));
            }
        }
    }
    Ok(back)
}

/// The tags to read back to check a planned file: those written and those to be left alone.
pub fn tags_to_check(plan: &FilePlan) -> Vec<&'static str> {
    let mut tags: Vec<&'static str> = plan.tags.iter().map(|t| t.tag).collect();
    tags.extend(&plan.unchanged);
    tags.sort_unstable();
    tags.dedup();
    tags
}

fn normalised(tag: &str, values: &[String]) -> Vec<String> {
    values.iter().map(|v| if is_date_tag(tag) { exiftool_date(v) } else { v.clone() }).collect()
}

/// Compares a written copy with its plan and its source (SPECIFICATION §10.2 step 4). Returns
/// every difference; none means the copy is right.
pub fn verify(plan: &FilePlan, copy: &ReadBack, source: &ReadBack) -> Vec<String> {
    let mut differences = Vec::new();
    let mut expected: Vec<(&str, Vec<String>)> = Vec::new();
    for t in &plan.tags {
        match expected.iter_mut().find(|(tag, _)| *tag == t.tag) {
            Some((_, values)) => values.push(t.value.clone()),
            None => expected.push((t.tag, vec![t.value.clone()])),
        }
    }
    let none = Vec::new();
    for (tag, values) in &expected {
        let want = normalised(tag, values);
        let got = normalised(tag, copy.values.get(*tag).unwrap_or(&none));
        if want != got {
            differences.push(format!("{tag}: expected {want:?}, read back {got:?}"));
        }
    }
    for tag in &plan.unchanged {
        let before = source.values.get(*tag).unwrap_or(&none);
        let after = copy.values.get(*tag).unwrap_or(&none);
        if before != after {
            differences
                .push(format!("{tag} should be as in the scan ({before:?}), read back {after:?}"));
        }
    }
    match (&source.image_data_hash, &copy.image_data_hash) {
        (Some(a), Some(b)) if a == b => {}
        (a, b) => differences.push(format!("the image data changed: scan {a:?}, copy {b:?}")),
    }
    if let Some(d) = plan.file_date {
        let want = file_date_value(d);
        let got = copy.file_modify_date.as_deref().unwrap_or("");
        if !got.starts_with(&want) {
            differences.push(format!("file date: expected {want}, read back {got:?}"));
        }
    }
    differences
}

/// The tags written, for the log: `Tag=value`.
pub fn tags_for_log(tags: &[TagValue]) -> Vec<String> {
    tags.iter().map(|t| format!("{}={}", t.tag, t.value)).collect()
}

/// The values read back, keyed by tag (for tests and diagnostics).
pub fn values_of<'a>(back: &'a ReadBack, tag: &str) -> &'a [String] {
    back.values.get(tag).map_or(&[], Vec::as_slice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::tests::start;
    use rgscan_core::model::Role;
    use rgscan_core::plan::{DATE_TAGS, DIGITAL_SOURCE_TYPE};
    use std::path::PathBuf;

    fn tag(tag: &'static str, value: &str) -> TagValue {
        TagValue { tag, value: value.into() }
    }

    struct Setup {
        _dir: tempfile::TempDir,
        scans: PathBuf,
        archive: PathBuf,
        guard: ScansGuard,
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let scans = dir.path().join("01 Scans").join("2003-01 Été à Nouméa");
        let archive = dir.path().join("02 Archive").join("2003-01 Été.rgscan-incomplete");
        std::fs::create_dir_all(&scans).unwrap();
        std::fs::create_dir_all(&archive).unwrap();
        let guard = ScansGuard::new(Some(dir.path().join("01 Scans")));
        Setup { _dir: dir, scans, archive, guard }
    }

    /// A small scan in each format, different pixels so the hashes differ.
    fn scan(dir: &Path, name: &str, shade: u8) -> PathBuf {
        let path = dir.join(name);
        let img =
            image::RgbImage::from_fn(16, 12, |x, y| image::Rgb([shade, x as u8 * 9, y as u8 * 11]));
        img.save(&path).unwrap();
        path
    }

    /// Every file's name, size, modified time and full SHA-256.
    fn snapshot(dir: &Path) -> Vec<(String, u64, std::time::SystemTime, String)> {
        let mut out: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let p = e.unwrap().path();
                let m = std::fs::metadata(&p).unwrap();
                let hash = rgscan_files::source_check::sha256_file(&p).unwrap();
                (
                    p.file_name().unwrap().to_string_lossy().into_owned(),
                    m.len(),
                    m.modified().unwrap(),
                    hash,
                )
            })
            .collect();
        out.sort();
        out
    }

    fn plan_for(source: &str, tags: Vec<TagValue>) -> FilePlan {
        FilePlan {
            seq: 1,
            role: Role::Front,
            source: source.into(),
            source_folder: "2003-01 Été à Nouméa".into(),
            final_name: "x.jpg".into(),
            temp_name: "x.rgscan-tmp.jpg".into(),
            tags,
            unchanged: Vec::new(),
            file_date: None,
            notes: Default::default(),
        }
    }

    fn full_tags(source: &str) -> Vec<TagValue> {
        vec![
            tag("EXIF:DateTimeOriginal", "2009:06:01 12:00:00"),
            tag("EXIF:CreateDate", "2009:06:01 12:00:00"),
            tag("EXIF:ModifyDate", "2009:06:01 12:00:00"),
            tag("XMP-exif:DateTimeOriginal", "2009:06:01 12:00:00"),
            tag("XMP-xmp:CreateDate", "2009:06:01 12:00:00"),
            tag("XMP-photoshop:DateCreated", "2009-06"),
            tag("XMP-dc:Title", "Été à Nouméa (back)"),
            tag("XMP-iptcExt:Event", "Été à Nouméa"),
            tag("XMP-dc:Description", "Line one\nLine two"),
            tag("EXIF:ImageDescription", "Line one\nLine two"),
            tag("XMP-dc:Subject", "beach"),
            tag("XMP-dc:Subject", "Noël"),
            tag("XMP-iptcCore:Location", "Anse Vata"),
            tag("XMP-photoshop:City", "Nouméa"),
            tag("XMP-photoshop:State", "Province Sud"),
            tag("XMP-photoshop:Country", "Nouvelle-Calédonie"),
            tag("XMP-iptcExt:DigitalSourceType", DIGITAL_SOURCE_TYPE),
            tag("XMP-xmpMM:PreservedFileName", source),
            tag("XMP-dc:Source", &format!("2003-01 Été à Nouméa/{source}")),
            tag("EXIF:Orientation", "6"),
            tag("XMP-dc:Creator", "A. Person"),
            tag("EXIF:Artist", "A. Person"),
            tag("XMP-dc:Rights", "© the family"),
            tag("EXIF:Copyright", "© the family"),
            tag("IPTC:ObjectName", "Été à Nouméa (back)"),
            tag("IPTC:Caption-Abstract", "Line one\nLine two"),
            tag("IPTC:Keywords", "beach"),
            tag("IPTC:Keywords", "Noël"),
        ]
    }

    /// Writes `plan` from `source` into the archive folder and checks it.
    fn write_and_check(
        s: &Setup,
        tool: &mut ExifTool,
        source: &Path,
        plan: &FilePlan,
    ) -> (PathBuf, Vec<String>) {
        let ext = source.extension().unwrap().to_string_lossy().to_lowercase();
        let output = s.archive.join(format!("copy.rgscan-tmp.{ext}"));
        let _ = std::fs::remove_file(&output);
        let req = WriteRequest {
            source,
            output: &output,
            tags: &plan.tags,
            file_date: plan.file_date,
            iptc_iim: plan.tags.iter().any(|t| t.tag.starts_with("IPTC:")),
        };
        write_copy(tool, &req, &s.guard).unwrap();
        let tags = tags_to_check(plan);
        let src = read_back(tool, source, &tags).unwrap();
        let copy = read_back(tool, &output, &tags).unwrap();
        (output, verify(plan, &copy, &src))
    }

    /// SPECIFICATION §16: JPEG, TIFF and PNG, every tag of §9 written and read back, the
    /// image data unchanged, and the scans untouched (byte for byte).
    #[test]
    fn every_tag_is_written_and_verified_in_jpeg_tiff_and_png() {
        let s = setup();
        let mut tool = start();
        let sources = [
            scan(&s.scans, "FastFoto_0001.jpg", 10),
            scan(&s.scans, "FastFoto_0002.tif", 20),
            scan(&s.scans, "FastFoto_0003.png", 30),
        ];
        let before = snapshot(&s.scans);
        for source in &sources {
            let name = source.file_name().unwrap().to_string_lossy().into_owned();
            let mut plan = plan_for(&name, full_tags(&name));
            plan.file_date = Some(jiff::civil::date(2009, 6, 1).at(12, 0, 0, 0));
            let (output, differences) = write_and_check(&s, &mut tool, source, &plan);
            assert_eq!(differences, Vec::<String>::new(), "{name}");
            assert!(output.exists());
        }
        assert_eq!(snapshot(&s.scans), before, "the scans are byte for byte as they were");
        tool.close();
    }

    /// The maintainer's request (2026-12-03): a multi-line description with apostrophes,
    /// quotes, accents and a semicolon is written and read back identical.
    #[test]
    fn a_multi_line_description_round_trips_exactly() {
        let s = setup();
        let mut tool = start();
        let source = scan(&s.scans, "FastFoto_0001.jpg", 40);
        let text = "Grandma's 80th; \"the big one\"\nÉté à Nouméa — crème brûlée\n\tTabbed, and a back\\slash";
        let plan = plan_for(
            "FastFoto_0001.jpg",
            vec![
                tag("XMP-dc:Description", text),
                tag("EXIF:ImageDescription", text),
                tag("IPTC:Caption-Abstract", text),
            ],
        );
        let (output, differences) = write_and_check(&s, &mut tool, &source, &plan);
        assert_eq!(differences, Vec::<String>::new());
        let back = read_back(
            &mut tool,
            &output,
            &["XMP-dc:Description", "EXIF:ImageDescription", "IPTC:Caption-Abstract"],
        )
        .unwrap();
        for t in ["XMP-dc:Description", "EXIF:ImageDescription", "IPTC:Caption-Abstract"] {
            assert_eq!(values_of(&back, t), [text.to_string()], "{t}");
        }
        tool.close();
    }

    /// Keep existing and Unknown: the date tags are not written and read back as in the
    /// scan.
    #[test]
    fn dates_left_alone_stay_as_in_the_scan() {
        let s = setup();
        let mut tool = start();
        // A scan that already has a capture date (made with ExifTool, as test data).
        let blank = scan(&s.scans, "blank.jpg", 50);
        let dated = s.scans.join("FastFoto_0001.jpg");
        let out = tool
            .execute(
                [
                    "-EXIF:DateTimeOriginal=1990:03:05 10:20:30",
                    "-o",
                    &dated.display().to_string(),
                    &blank.display().to_string(),
                ],
                command_timeout(1),
            )
            .unwrap();
        assert!(out.stdout.contains("1 image files created"), "{out:?}");
        let mut plan = plan_for("FastFoto_0001.jpg", vec![tag("XMP-dc:Title", "Trip")]);
        plan.unchanged = DATE_TAGS.to_vec();
        let (output, differences) = write_and_check(&s, &mut tool, &dated, &plan);
        assert_eq!(differences, Vec::<String>::new());
        let back = read_back(&mut tool, &output, &["EXIF:DateTimeOriginal"]).unwrap();
        assert_eq!(values_of(&back, "EXIF:DateTimeOriginal"), ["1990:03:05 10:20:30"]);
        tool.close();
    }

    #[test]
    fn differences_are_found() {
        let s = setup();
        let mut tool = start();
        let source = scan(&s.scans, "FastFoto_0001.jpg", 60);
        let plan = plan_for("FastFoto_0001.jpg", vec![tag("XMP-dc:Title", "Trip")]);
        let (output, differences) = write_and_check(&s, &mut tool, &source, &plan);
        assert!(differences.is_empty());
        let tags = tags_to_check(&plan);
        let src = read_back(&mut tool, &source, &tags).unwrap();
        let copy = read_back(&mut tool, &output, &tags).unwrap();
        // A different title expected.
        let other = plan_for("FastFoto_0001.jpg", vec![tag("XMP-dc:Title", "Other")]);
        assert_eq!(verify(&other, &copy, &src).len(), 1);
        // Different image data.
        let another = scan(&s.scans, "FastFoto_0002.jpg", 61);
        let src2 = read_back(&mut tool, &another, &tags).unwrap();
        let found = verify(&plan, &copy, &src2);
        assert!(found.iter().any(|d| d.contains("image data changed")), "{found:?}");
        // A date that should have been left alone.
        let mut keep = plan.clone();
        keep.unchanged = vec!["XMP-dc:Title"];
        let found = verify(&keep, &copy, &src);
        assert!(found.iter().any(|d| d.contains("should be as in the scan")), "{found:?}");
        tool.close();
    }

    #[test]
    fn exiftool_never_writes_over_an_existing_file() {
        let s = setup();
        let mut tool = start();
        let source = scan(&s.scans, "FastFoto_0001.jpg", 70);
        let output = s.archive.join("a.rgscan-tmp.jpg");
        std::fs::write(&output, b"already here").unwrap();
        let tags = [tag("XMP-dc:Title", "Trip")];
        let req = WriteRequest {
            source: &source,
            output: &output,
            tags: &tags,
            file_date: None,
            iptc_iim: false,
        };
        assert!(matches!(write_copy(&mut tool, &req, &s.guard), Err(WriteError::NotWritten(_))));
        assert_eq!(std::fs::read(&output).unwrap(), b"already here");
        tool.close();
    }

    #[test]
    fn unsafe_commands_are_refused_before_anything_runs() {
        let s = setup();
        let source = s.scans.join("FastFoto_0001.jpg");
        let tags = [tag("XMP-dc:Title", "Trip")];
        fn request<'a>(
            source: &'a Path,
            output: &'a Path,
            tags: &'a [TagValue],
        ) -> WriteRequest<'a> {
            WriteRequest { source, output, tags, file_date: None, iptc_iim: false }
        }
        let req = |output| request(&source, output, &tags);
        let in_scans = s.scans.join("x.rgscan-tmp.jpg");
        assert!(matches!(write_args(&req(&in_scans), &s.guard), Err(Refused::InScans(_))));
        let not_temp = s.archive.join("x.jpg");
        assert!(matches!(write_args(&req(&not_temp), &s.guard), Err(Refused::NotTemporary(_))));
        assert!(matches!(
            write_args(&req(Path::new("x.rgscan-tmp.jpg")), &s.guard),
            Err(Refused::NotAbsolute(_))
        ));
        let same = WriteRequest {
            source: &in_scans,
            output: &in_scans,
            tags: &tags,
            file_date: None,
            iptc_iim: false,
        };
        assert!(matches!(write_args(&same, &s.guard), Err(Refused::SameAsSource(_))));
        let output = s.archive.join("x.rgscan-tmp.jpg");
        for bad in ["-overwrite_original", "TagsFromFile=x", "", "XMP:Title -o", "-tagsFromFile"] {
            let bad_tags =
                [TagValue { tag: Box::leak(bad.to_string().into_boxed_str()), value: "x".into() }];
            let r = WriteRequest {
                source: &source,
                output: &output,
                tags: &bad_tags,
                file_date: None,
                iptc_iim: false,
            };
            assert!(matches!(write_args(&r, &s.guard), Err(Refused::BadTag(_))), "{bad}");
        }
        // A good command: `-o` with the temporary output, then the scan, last.
        let args = write_args(&req(&output), &s.guard).unwrap();
        let n = args.len();
        assert_eq!(args[n - 3], "-o");
        assert_eq!(args[n - 2], output.display().to_string());
        assert_eq!(args[n - 1], source.display().to_string());
        assert!(args.iter().all(|a| !a.contains("overwrite_original") && !a.contains('\n')));
        assert!(args.contains(&"-XMP-dc:Title#=Trip".to_string()));
    }

    #[test]
    fn escapes_and_date_forms() {
        assert_eq!(escape("a\nb\\c\td\r"), r"a\nb\\c\td\r");
        assert_eq!(escape("bell\u{7}"), r"bell\x07");
        assert_eq!(escape("Été \"x\" 'y'; z"), "Été \"x\" 'y'; z");
        assert_eq!(exiftool_date("2009-06-14T12:01:00"), "2009:06:14 12:01:00");
        assert_eq!(exiftool_date("2009-06"), "2009:06");
        assert_eq!(exiftool_date("2009"), "2009");
        assert_eq!(exiftool_date("2009:06:14 12:01:00"), "2009:06:14 12:01:00");
    }

    /// Paths over 260 characters (the maintainer's request, 2026-12-03): written and read
    /// back with ExifTool's WindowsLongPath option.
    #[test]
    fn long_paths_are_written_and_read() {
        let s = setup();
        let mut tool = start();
        let source = scan(&s.scans, "FastFoto_0001.jpg", 80);
        let deep = s.archive.join("a".repeat(100)).join("b".repeat(100));
        std::fs::create_dir_all(&deep).unwrap();
        let output = deep.join("2003-01 Été à Nouméa 0001.rgscan-tmp.jpg");
        assert!(output.display().to_string().len() > 300);
        let tags = [tag("XMP-dc:Title", "Long")];
        let req = WriteRequest {
            source: &source,
            output: &output,
            tags: &tags,
            file_date: None,
            iptc_iim: false,
        };
        write_copy(&mut tool, &req, &s.guard).unwrap();
        let back = read_back(&mut tool, &output, &["XMP-dc:Title"]).unwrap();
        assert_eq!(values_of(&back, "XMP-dc:Title"), ["Long"]);
        assert!(back.image_data_hash.is_some());
        tool.close();
    }

    /// The scans can be read-only: nothing needs to write there.
    #[test]
    fn read_only_scans_are_exported() {
        let s = setup();
        let mut tool = start();
        let source = scan(&s.scans, "FastFoto_0001.jpg", 90);
        let mut perms = std::fs::metadata(&source).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&source, perms.clone()).unwrap();
        let before = snapshot(&s.scans);
        let plan = plan_for("FastFoto_0001.jpg", full_tags("FastFoto_0001.jpg"));
        let (_, differences) = write_and_check(&s, &mut tool, &source, &plan);
        assert_eq!(differences, Vec::<String>::new());
        assert_eq!(snapshot(&s.scans), before);
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&source, perms).unwrap();
        tool.close();
    }
}
