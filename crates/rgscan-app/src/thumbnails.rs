// SPDX-License-Identifier: GPL-3.0-or-later
//! Thumbnails and large previews, made on a small pool of worker threads (SPECIFICATION §12.3).
//!
//! As in RGView's loader, the pool takes its jobs from queues that the UI replaces as the view
//! changes: previews first, then thumbnails in the order asked for (the visible ones first).
//! Results carry the generation they were asked for, so the UI drops results for an event that
//! is no longer open.
//!
//! Scans are only opened for reading. A thumbnail is looked up in the cache first; otherwise
//! the small thumbnail embedded in the file (if any) is shown at once, then the scan is decoded,
//! reduced and cached. The file's own orientation (from ExifTool) is applied; RGScan's rotation
//! is applied by the UI for thumbnails, and here for previews.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageFormat, ImageReader, RgbImage};
use rgscan_core::project::Rotation;
use rgscan_files::thumb_cache::ThumbCache;

/// Longest side of a thumbnail, in pixels: a grid tile at 200% display scaling.
pub const THUMB_SIZE: u32 = 256;
/// Names how thumbnails are made, as part of the cache key.
const THUMB_VARIANT: &str = "rgscan-thumb-256-q85";
/// An embedded thumbnail smaller than this is not worth showing.
const EMBEDDED_MIN: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbJob {
    /// The photo item's key (its main file name).
    pub key: String,
    pub path: PathBuf,
    /// The file's EXIF orientation (1–8), if any.
    pub orientation: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PreviewJob {
    pub key: String,
    /// Which file of the item: 0 front, 1 enhanced copy, 2 back.
    pub role: u8,
    pub path: PathBuf,
    pub orientation: Option<u16>,
    pub rotation: Rotation,
    /// The largest size to show, in physical pixels.
    pub max_width: u32,
    pub max_height: u32,
}

pub enum Done {
    /// `sharp` is false for an embedded thumbnail; the sharp one follows.
    Thumb {
        generation: u64,
        key: String,
        image: Result<RgbImage, String>,
        sharp: bool,
    },
    Preview {
        generation: u64,
        job: PreviewJob,
        image: Result<RgbImage, String>,
    },
}

#[derive(Default)]
struct Queues {
    generation: u64,
    previews: VecDeque<PreviewJob>,
    thumbs: VecDeque<ThumbJob>,
    /// Thumbnail keys being made now, so a key asked for again is not made twice.
    in_flight: HashSet<String>,
    stop: bool,
}

struct Shared {
    queues: Mutex<Queues>,
    wake: Condvar,
    cache: Option<ThumbCache>,
    on_done: Box<dyn Fn(Done) + Send + Sync>,
}

fn lock(m: &Mutex<Queues>) -> MutexGuard<'_, Queues> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Workers {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

enum Job {
    Thumb(ThumbJob),
    Preview(PreviewJob),
}

impl Workers {
    /// Starts `threads` workers. `on_done` is called on a worker thread.
    pub fn start(
        cache: Option<ThumbCache>,
        threads: usize,
        on_done: impl Fn(Done) + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            queues: Mutex::new(Queues::default()),
            wake: Condvar::new(),
            cache,
            on_done: Box::new(on_done),
        });
        let threads = (0..threads.max(1))
            .map(|n| {
                let shared = shared.clone();
                thread::Builder::new()
                    .name(format!("thumbnails-{n}"))
                    .spawn(move || work(&shared))
                    .expect("could not start a thumbnail thread")
            })
            .collect();
        Self { shared, threads }
    }

    /// A sensible number of workers: leave a core for the UI, at most four (the disk is
    /// usually the limit beyond that).
    pub fn default_threads() -> usize {
        thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(1)).clamp(1, 4)
    }

    /// Replaces the thumbnail queue. A new generation also drops the queued previews.
    pub fn set_thumbs(&self, generation: u64, jobs: Vec<ThumbJob>) {
        let mut q = lock(&self.shared.queues);
        if q.generation != generation {
            q.previews.clear();
        }
        q.generation = generation;
        q.thumbs = jobs.into();
        drop(q);
        self.shared.wake.notify_all();
    }

    /// Replaces the preview queue (the shown photo first, then its neighbours).
    pub fn set_previews(&self, generation: u64, jobs: Vec<PreviewJob>) {
        let mut q = lock(&self.shared.queues);
        if q.generation != generation {
            q.thumbs.clear();
        }
        q.generation = generation;
        q.previews = jobs.into();
        drop(q);
        self.shared.wake.notify_all();
    }

    /// Stops the workers once their current job is done.
    pub fn stop(self) {
        lock(&self.shared.queues).stop = true;
        self.shared.wake.notify_all();
        for t in self.threads {
            let _ = t.join();
        }
    }
}

fn work(shared: &Shared) {
    loop {
        let (generation, job) = {
            let mut q = lock(&shared.queues);
            loop {
                if q.stop {
                    return;
                }
                if let Some(p) = q.previews.pop_front() {
                    break (q.generation, Job::Preview(p));
                }
                if let Some(t) = q.thumbs.pop_front() {
                    if q.in_flight.insert(t.key.clone()) {
                        break (q.generation, Job::Thumb(t));
                    }
                    continue;
                }
                q = shared.wake.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        match job {
            Job::Thumb(job) => {
                let early = |img: RgbImage| {
                    (shared.on_done)(Done::Thumb {
                        generation,
                        key: job.key.clone(),
                        image: Ok(img),
                        sharp: false,
                    });
                };
                let image =
                    make_thumbnail(shared.cache.as_ref(), &job.path, job.orientation, early);
                if let Err(e) = &image {
                    tracing::warn!("thumbnail of {}: {e}", job.path.display());
                }
                lock(&shared.queues).in_flight.remove(&job.key);
                (shared.on_done)(Done::Thumb { generation, key: job.key, image, sharp: true });
            }
            Job::Preview(job) => {
                let image = make_preview(&job);
                if let Err(e) = &image {
                    tracing::warn!("preview of {}: {e}", job.path.display());
                }
                (shared.on_done)(Done::Preview { generation, job, image });
            }
        }
    }
}

/// Decodes a scan, whatever its extension says.
fn decode(path: &Path) -> Result<DynamicImage, String> {
    ImageReader::open(path)
        .and_then(ImageReader::with_guessed_format)
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())
}

/// Applies an EXIF orientation (1–8); anything else is left as it is.
pub fn orient(img: DynamicImage, orientation: Option<u16>) -> DynamicImage {
    let mut img = img;
    if let Some(o) = orientation.and_then(|o| u8::try_from(o).ok()).and_then(Orientation::from_exif)
    {
        img.apply_orientation(o);
    }
    img
}

/// Turns an image clockwise by RGScan's rotation.
pub fn rotate(img: RgbImage, rotation: Rotation) -> RgbImage {
    match rotation.quarter_turns() {
        1 => image::imageops::rotate90(&img),
        2 => image::imageops::rotate180(&img),
        3 => image::imageops::rotate270(&img),
        _ => img,
    }
}

/// True if the orientation swaps width and height.
fn swaps_sides(orientation: Option<u16>) -> bool {
    matches!(orientation, Some(5..=8))
}

/// The thumbnail embedded in the file's EXIF data, if it is big enough to show.
fn embedded_thumbnail(path: &Path) -> Option<DynamicImage> {
    let mut reader = BufReader::new(fs::File::open(path).ok()?);
    let exif = exif::Reader::new().read_from_container(&mut reader).ok()?;
    let field = |tag| exif.get_field(tag, exif::In::THUMBNAIL)?.value.get_uint(0);
    let offset = field(exif::Tag::JPEGInterchangeFormat)? as usize;
    let length = field(exif::Tag::JPEGInterchangeFormatLength)? as usize;
    let bytes = exif.buf().get(offset..offset.checked_add(length)?)?;
    let img = image::load_from_memory_with_format(bytes, ImageFormat::Jpeg).ok()?;
    (img.width().max(img.height()) >= EMBEDDED_MIN).then_some(img)
}

/// Makes (or reads from the cache) a scan's thumbnail, with the file's orientation applied.
/// `early` gets the embedded thumbnail first, when there is one and the cache had none.
pub fn make_thumbnail(
    cache: Option<&ThumbCache>,
    path: &Path,
    orientation: Option<u16>,
    early: impl FnOnce(RgbImage),
) -> Result<RgbImage, String> {
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    // The orientation is part of the key, so a changed tag gives a new thumbnail.
    let variant = format!("{THUMB_VARIANT}-o{}", orientation.unwrap_or(1));
    let key = ThumbCache::key(path, meta.len(), meta.modified().ok(), &variant);
    if let Some(jpeg) = cache.and_then(|c| c.get(&key))
        && let Ok(img) = image::load_from_memory_with_format(&jpeg, ImageFormat::Jpeg)
    {
        return Ok(img.to_rgb8());
    }
    if let Some(small) = embedded_thumbnail(path) {
        early(orient(small, orientation).to_rgb8());
    }
    let full = decode(path)?;
    let thumb = orient(full.thumbnail(THUMB_SIZE, THUMB_SIZE), orientation).to_rgb8();
    if let Some(cache) = cache {
        let mut jpeg = Cursor::new(Vec::new());
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85);
        match thumb.write_with_encoder(encoder) {
            Ok(()) => {
                if let Err(e) = cache.put(&key, jpeg.get_ref()) {
                    tracing::warn!("could not cache the thumbnail of {}: {e}", path.display());
                }
            }
            Err(e) => tracing::warn!("could not encode the thumbnail of {}: {e}", path.display()),
        }
    }
    Ok(thumb)
}

/// Decodes a scan for the large preview, reduced to fit the given size after the file's
/// orientation and RGScan's rotation are applied.
pub fn make_preview(job: &PreviewJob) -> Result<RgbImage, String> {
    let full = decode(&job.path)?;
    let quarter = job.rotation.quarter_turns() % 2 == 1;
    let (w, h) = if swaps_sides(job.orientation) != quarter {
        (job.max_height, job.max_width)
    } else {
        (job.max_width, job.max_height)
    };
    let fitted = if full.width() > w || full.height() > h {
        full.resize(w.max(1), h.max(1), FilterType::Triangle)
    } else {
        full
    };
    Ok(rotate(orient(fitted, job.orientation).to_rgb8(), job.rotation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rgscan_files::{OwnAreas, ScansGuard};
    use std::sync::mpsc;
    use std::time::Duration;

    /// A 300 × 200 JPEG: red on the left half, blue on the right.
    fn scan(dir: &Path, name: &str) -> PathBuf {
        let img = RgbImage::from_fn(300, 200, |x, _| {
            if x < 150 { image::Rgb([220, 20, 20]) } else { image::Rgb([20, 20, 220]) }
        });
        let path = dir.join(name);
        img.save(&path).unwrap();
        path
    }

    fn cache(dir: &Path) -> ThumbCache {
        let areas = OwnAreas::new(ScansGuard::default()).with_area(dir.join("cache"));
        ThumbCache::new(dir.join("cache").join("thumbs"), areas)
    }

    fn is_red(p: &image::Rgb<u8>) -> bool {
        p[0] > 150 && p[2] < 100
    }

    #[test]
    fn thumbnails_are_reduced_oriented_and_cached() {
        let dir = tempfile::tempdir().unwrap();
        let path = scan(dir.path(), "FastFoto_0001.jpg");
        let cache = cache(dir.path());
        let t =
            make_thumbnail(Some(&cache), &path, None, |_| panic!("no embedded thumbnail")).unwrap();
        assert_eq!(t.dimensions(), (256, 171));
        assert!(is_red(t.get_pixel(10, 85)));
        assert_eq!(fs::read_dir(cache.dir()).unwrap().count(), 1);

        // Orientation 6 (turn 90° clockwise to view): portrait, red at the top.
        let t = make_thumbnail(Some(&cache), &path, Some(6), |_| {}).unwrap();
        assert_eq!(t.dimensions(), (171, 256));
        assert!(is_red(t.get_pixel(85, 10)));
        assert_eq!(fs::read_dir(cache.dir()).unwrap().count(), 2, "cached apart");

        // From the cache: the scan is not decoded again. Its contents are spoilt here, with the
        // same size and modified time, so only a cache hit can still give the thumbnail.
        let meta = fs::metadata(&path).unwrap();
        fs::write(&path, vec![0u8; meta.len() as usize]).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(meta.modified().unwrap())
            .unwrap();
        assert!(make_thumbnail(None, &path, Some(6), |_| {}).is_err());
        let again = make_thumbnail(Some(&cache), &path, Some(6), |_| {}).unwrap();
        assert_eq!(again.dimensions(), (171, 256));
    }

    #[test]
    fn an_embedded_thumbnail_is_shown_first() {
        let dir = tempfile::tempdir().unwrap();
        let path = scan(dir.path(), "a.jpg");
        let small = dir.path().join("small.jpg");
        RgbImage::from_pixel(160, 107, image::Rgb([20, 20, 220])).save(&small).unwrap();
        let mut tool = rgscan_metadata::ExifTool::start(
            &rgscan_metadata::locate(None, &rgscan_metadata::bundled_dirs()).unwrap(),
        )
        .unwrap();
        let mut embed = std::ffi::OsString::from("-ThumbnailImage<=");
        embed.push(small.as_os_str());
        let args = ["-overwrite_original".into(), embed, path.clone().into_os_string()];
        tool.execute(&args, Duration::from_secs(30)).unwrap();
        tool.close();

        let mut early = None;
        let sharp = make_thumbnail(None, &path, None, |img| early = Some(img)).unwrap();
        assert_eq!(early.map(|e| e.dimensions()), Some((160, 107)));
        assert_eq!(sharp.dimensions(), (256, 171));
    }

    #[test]
    fn a_broken_scan_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.jpg");
        fs::write(&path, b"not a picture").unwrap();
        assert!(make_thumbnail(None, &path, None, |_| {}).is_err());
        assert!(make_thumbnail(None, &dir.path().join("gone.jpg"), None, |_| {}).is_err());
    }

    #[test]
    fn previews_fit_after_orientation_and_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let path = scan(dir.path(), "a.jpg");
        let job = |orientation, turns, w, h| PreviewJob {
            key: "a.jpg".into(),
            role: 0,
            path: path.clone(),
            orientation,
            rotation: Rotation::from_quarter_turns(turns),
            max_width: w,
            max_height: h,
        };
        assert_eq!(make_preview(&job(None, 0, 150, 150)).unwrap().dimensions(), (150, 100));
        assert_eq!(make_preview(&job(None, 1, 150, 150)).unwrap().dimensions(), (100, 150));
        // Turned by both: back to landscape.
        assert_eq!(make_preview(&job(Some(6), 1, 1000, 1000)).unwrap().dimensions(), (300, 200));
        // Not enlarged.
        assert_eq!(make_preview(&job(None, 0, 4000, 4000)).unwrap().dimensions(), (300, 200));
        // Rotated right: the red left half is now at the top.
        let p = make_preview(&job(None, 1, 1000, 1000)).unwrap();
        assert!(is_red(p.get_pixel(100, 10)));
    }

    #[test]
    fn workers_make_every_thumbnail_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<PathBuf> = (0..6).map(|i| scan(dir.path(), &format!("{i}.jpg"))).collect();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let workers = Workers::start(Some(cache(dir.path())), 2, move |done| {
            let _ = tx.lock().unwrap().send(match done {
                Done::Thumb { key, sharp, image, .. } => (key, sharp, image.is_ok()),
                Done::Preview { job, image, .. } => {
                    (format!("preview {}", job.key), true, image.is_ok())
                }
            });
        });
        let jobs: Vec<ThumbJob> = paths
            .iter()
            .map(|p| ThumbJob {
                key: p.file_name().unwrap().to_string_lossy().into(),
                path: p.clone(),
                orientation: None,
            })
            .collect();
        // Asked twice, as when the view scrolls: each is made, and none is lost.
        workers.set_thumbs(1, jobs.clone());
        workers.set_thumbs(1, jobs);
        let mut got = Vec::new();
        while let Ok(r) = rx.recv_timeout(Duration::from_secs(30)) {
            got.push(r);
            if got.len() >= 6 {
                break;
            }
        }
        // No more arrive.
        while let Ok(r) = rx.recv_timeout(Duration::from_millis(500)) {
            got.push(r);
        }
        got.sort();
        assert!(got.iter().all(|(_, sharp, ok)| *sharp && *ok), "{got:?}");
        assert!(got.len() <= 12, "{got:?}");
        let keys: HashSet<&str> = got.iter().map(|(k, ..)| k.as_str()).collect();
        assert_eq!(keys.len(), 6);
        workers.stop();
    }
}
