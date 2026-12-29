//! Turning a picture file into pixels, on a worker thread.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};

use crate::colour_profile::ColourProfile;
use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
use image::metadata::Orientation;
use image::{
    AnimationDecoder, DynamicImage, Frames, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
};

pub struct Frame {
    pub image: RgbaImage,
    /// How long to show this frame; 0 for a still picture.
    pub delay_ms: u32,
}

pub struct Decoded {
    /// One frame for a still picture, several for an animation.
    pub frames: Vec<Frame>,
    /// The format's name ("JPEG", "HEIC", "RAW (NEF)"…).
    pub format: Option<&'static str>,
    /// What its colours are, if the file says. The pixels are as in the file.
    pub colours: Option<ColourProfile>,
    /// An animation too big to keep: `frames` has the first, and `play` gives them all.
    pub long: bool,
}

impl Decoded {
    /// What its pixels take in memory.
    #[cfg(any(test, feature = "testing"))]
    pub fn bytes(&self) -> u64 {
        self.frames.iter().map(|f| f.image.as_raw().len() as u64).sum()
    }

    pub fn size(&self) -> (u32, u32) {
        self.frames.first().map(|f| f.image.dimensions()).unwrap_or((0, 0))
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn open(path: &Path) -> Result<BufReader<File>, String> {
    File::open(path).map(BufReader::new).map_err(err)
}

// --- limits --------------------------------------------------------------------------------
//
// A few bytes can claim to be a picture of any size, and a thumbnail is made of every file in a
// folder that is shown: nobody has to open it. So what a picture would take in memory is counted
// first, from what its header says.

const MIB: u64 = 1024 * 1024;

/// The most a picture's pixels may take, at 4 bytes each: 268 megapixels. (The biggest cameras
/// give 151 megapixels, phones 200.)
const MAX_PIXELS: u64 = 1024 * MIB;
/// The most its decoder may take, for pixels as the file has them (151 megapixels of 16-bit RGB
/// are 870 MiB).
const MAX_DECODER: u64 = 2048 * MIB;
/// The most a frame of an animation may take: 67 megapixels, eight 4K screens.
const MAX_FRAME: u64 = 256 * MIB;
/// An animation up to this size is kept whole; of a longer one the frames are read while it plays.
const MAX_KEPT_FRAMES: u64 = 256 * MIB;
/// What all pictures being decoded at once may take together. The others wait, first come, first
/// served.
const MAX_AT_ONCE: u64 = 2048 * MIB;
/// What a PNG may take besides its pixels and what its file holds as it is. This is for the colour
/// profile, which is packed: that of a small file could unpack to gigabytes. (Real ones are a few
/// MiB at most, and in the other formats they aren't packed.)
const MAX_PNG_PROFILE: u64 = 16 * MIB;
/// What a frame takes besides its pixels, about.
const FRAME_EXTRA: u64 = 4096;

/// A picture in the background lets fewer than this many later ones that the user waits for go
/// before it. (Not any number: then it could wait for ever.)
const HEAD_START: u64 = 64;

/// Whether the user looks at an empty place until the picture is read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Priority {
    /// The viewer's pictures, and one being rotated.
    UserWaits,
    /// Thumbnails and exports.
    Background,
}

/// The memory that all pictures being decoded share.
struct SharedMemory {
    queue: Mutex<MemoryQueue>,
    changed: Condvar,
}

struct MemoryQueue {
    /// What the pictures being decoded now take, in bytes, by what they claim.
    taken: u64,
    /// How many have asked so far.
    asked: u64,
    /// Those that wait, the next one first: where each stands, and its own number.
    waiting: BTreeSet<(u64, u64)>,
}

static MEMORY: SharedMemory = SharedMemory::new();

/// Memory for decoding one picture, for as long as it is held.
pub struct Room {
    memory: &'static SharedMemory,
    bytes: u64,
}

impl Drop for Room {
    fn drop(&mut self) {
        self.memory.lock().taken -= self.bytes;
        self.memory.changed.notify_all();
    }
}

impl SharedMemory {
    const fn new() -> SharedMemory {
        let queue = MemoryQueue { taken: 0, asked: 0, waiting: BTreeSet::new() };
        SharedMemory { queue: Mutex::new(queue), changed: Condvar::new() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MemoryQueue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits for its turn, and then until `bytes` are free.
    fn wait_for(&'static self, bytes: u64, priority: Priority) -> Room {
        let mut queue = self.lock();
        queue.asked += 1;
        let number = queue.asked;
        let place = match priority {
            Priority::UserWaits => number,
            Priority::Background => number + HEAD_START,
        };
        queue.waiting.insert((place, number));
        // One alone always goes. Only the first in the queue may: a small picture that slipped past
        // a big one each time would keep the big one waiting for ever.
        while queue.waiting.first() != Some(&(place, number))
            || (queue.taken > 0 && queue.taken + bytes > MAX_AT_ONCE)
        {
            queue = self.changed.wait(queue).unwrap_or_else(|e| e.into_inner());
        }
        queue.waiting.remove(&(place, number));
        queue.taken += bytes;
        drop(queue);
        // There may be room for the next one too.
        self.changed.notify_all();
        Room { memory: self, bytes }
    }
}

fn pixel_bytes(w: u32, h: u32) -> u64 {
    (w as u64 * h as u64).saturating_mul(4)
}

fn too_large(w: u32, h: u32) -> String {
    t!("decode.too_large", width = w, height = h)
}

/// Waits until there is room for a picture of this size, `decoder` the bytes its decoder needs
/// besides. An error for one that is too large at any time.
pub fn room_for(w: u32, h: u32, decoder: u64, priority: Priority) -> Result<Room, String> {
    if pixel_bytes(w, h) > MAX_PIXELS || decoder > MAX_DECODER {
        return Err(too_large(w, h));
    }
    Ok(MEMORY.wait_for(pixel_bytes(w, h) + decoder, priority))
}

/// The same limits for a decoder of the image crate, which counts what it takes itself.
fn limits(max: u64) -> Limits {
    let mut l = Limits::no_limits();
    l.max_alloc = Some(max);
    l
}

/// The most a PNG's decoder may take: it counts all but the pixels. A profile too large for it is
/// left out, and the picture is read all the same.
fn png_limit(path: &Path) -> Result<u64, String> {
    // The chunks (texts, mostly) are held up to three times, in buffers that double as they grow.
    let chunks = std::fs::metadata(path).map_err(err)?.len().saturating_mul(4);
    Ok(chunks.saturating_add(MAX_PNG_PROFILE).min(MAX_DECODER))
}

/// The same for an animated one: it counts a line of pixels for every frame too.
fn animated_png_limit(path: &Path, width: u32) -> Result<u64, String> {
    /// The bytes that even an empty frame has in the file.
    const SMALLEST_FRAME: u64 = 54;
    let most_frames = std::fs::metadata(path).map_err(err)?.len() / SMALLEST_FRAME;
    let lines = most_frames.saturating_mul(width as u64 * 8);
    Ok(png_limit(path)?.saturating_add(lines).min(3 * MAX_FRAME))
}

/// The decoder for a still picture, by the file's contents.
fn still_decoder(path: &Path) -> Result<impl ImageDecoder, String> {
    let mut reader = ImageReader::open(path).map_err(err)?.with_guessed_format().map_err(err)?;
    let most = if reader.format() == Some(ImageFormat::Png) { png_limit(path)? } else { MAX_DECODER };
    reader.limits(limits(most));
    reader.into_decoder().map_err(err)
}

/// The ICC profile in the file.
pub fn profile_of(decoder: &mut impl ImageDecoder) -> Option<ColourProfile> {
    decoder.icc_profile().ok().flatten().map(ColourProfile::Icc)
}

/// Room for turning the picture at `path`.
pub fn room_for_file(path: &Path) -> Result<Room, String> {
    let decoder = still_decoder(path)?;
    let (w, h) = decoder.dimensions();
    room_for(w, h, decoder.total_bytes(), Priority::UserWaits)
}

// --- decoding ------------------------------------------------------------------------------

struct Animation {
    /// Of every frame.
    size: (u32, u32),
    colours: Option<ColourProfile>,
    frames: Frames<'static>,
}

/// None for a still picture.
fn animation(path: &Path, format: Option<ImageFormat>) -> Result<Option<Animation>, String> {
    // A frame is made of the one before and what changed: three buffers at most.
    let limits = limits(3 * MAX_FRAME);
    let (size, colours, frames) = match format {
        Some(ImageFormat::Gif) => {
            let mut d = GifDecoder::new(open(path)?).map_err(err)?;
            d.set_limits(limits).map_err(err)?;
            (d.dimensions(), None, d.into_frames())
        }
        Some(ImageFormat::Png) => {
            let png = |limit| PngDecoder::with_limits(open(path)?, self::limits(limit)).map_err(err);
            let mut first_look = png(png_limit(path)?)?;
            if !first_look.is_apng().map_err(err)? {
                return Ok(None);
            }
            let colours = profile_of(&mut first_look);
            let mut d = png(animated_png_limit(path, first_look.dimensions().0)?)?;
            d.set_limits(limits).map_err(err)?;
            (d.dimensions(), colours, d.apng().map_err(err)?.into_frames())
        }
        Some(ImageFormat::WebP) => {
            let mut d = WebPDecoder::new(open(path)?).map_err(err)?;
            if !d.has_animation() {
                return Ok(None);
            }
            (d.dimensions(), profile_of(&mut d), d.into_frames())
        }
        _ => return Ok(None),
    };
    if pixel_bytes(size.0, size.1) > MAX_FRAME {
        return Err(too_large(size.0, size.1));
    }
    Ok(Some(Animation { size, colours, frames }))
}

fn frame(f: image::Frame) -> Frame {
    let (n, d) = f.delay().numer_denom_ms();
    let ms = n.checked_div(d).unwrap_or(0);
    // Like browsers: a delay under 20 ms means "as fast as possible" and is slowed down.
    let delay_ms = if ms < 20 { 100 } else { ms };
    Frame { image: f.into_buffer(), delay_ms }
}

/// Reads the whole picture: every frame of an animation (of a long one the first, see
/// [`Decoded::long`]), a still picture turned the way its camera says (EXIF orientation).
pub fn decode(path: &Path) -> Result<Decoded, String> {
    read(path, MAX_KEPT_FRAMES, Priority::UserWaits)
}

/// Reads the picture, of an animation only the first frame, and what its colours are.
pub fn decode_first(path: &Path) -> Result<(RgbaImage, Option<ColourProfile>), String> {
    let Decoded { frames, colours, .. } = read(path, 0, Priority::Background)?;
    let first = frames.into_iter().next().ok_or_else(|| t!("decode.no_frames"))?;
    Ok((first.image, colours))
}

/// `keep`: the most an animation's frames may take; if they take more, the first is given.
fn read(path: &Path, keep: u64, priority: Priority) -> Result<Decoded, String> {
    // Those the image crate doesn't read: HEIC/AVIF (libheif), camera RAW (its preview, LibRaw).
    let still = |(image, colours), format| Decoded {
        frames: vec![Frame { image, delay_ms: 0 }],
        format,
        colours,
        long: false,
    };
    if let Some(kind) = crate::heif::kind(path) {
        return crate::heif::decode(path, priority).map(|img| still(img, Some(kind)));
    }
    if crate::raw::is_raw(path) {
        return crate::raw::decode(path, priority).map(|img| still(img, Some(raw_name(path))));
    }
    let image_format = ImageReader::open(path).map_err(err)?.with_guessed_format().map_err(err)?.format();
    let format = image_format.map(format_name);
    if let Some(Animation { size: (w, h), colours, frames: all }) = animation(path, image_format)? {
        let each = pixel_bytes(w, h) + FRAME_EXTRA;
        let _room = room_for(w, h, keep.max(2 * each), priority)?;
        let mut frames: Vec<Frame> = vec![];
        let mut long = false;
        for f in all {
            if !frames.is_empty() && (frames.len() as u64 + 1) * each > keep {
                long = true;
                frames.truncate(1);
                break;
            }
            frames.push(frame(f.map_err(err)?));
        }
        match frames.as_mut_slice() {
            [] => return Err(t!("decode.no_frames")),
            [only] if !long => only.delay_ms = 0,
            _ => {}
        }
        return Ok(Decoded { frames, format, colours, long });
    }
    let mut decoder = still_decoder(path)?;
    let (w, h) = decoder.dimensions();
    let _room = room_for(w, h, decoder.total_bytes(), priority)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let colours = profile_of(&mut decoder);
    let mut img = DynamicImage::from_decoder(decoder).map_err(err)?;
    img.apply_orientation(orientation);
    Ok(still((img.into_rgba8(), colours), format))
}

/// Plays a long animation, over and over: each frame when it is asked for, one more read ahead.
/// The reading (on a thread of its own) ends when the receiver is dropped.
pub fn play(path: PathBuf) -> async_channel::Receiver<Frame> {
    let (tx, rx) = async_channel::bounded(1);
    let pass = move || -> Result<bool, String> {
        let format = crate::folder::format_by_content(&path);
        let mut any = false;
        for f in animation(&path, format)?.into_iter().flat_map(|a| a.frames) {
            // A file cut off in the middle plays as far as it goes.
            let Ok(f) = f else { break };
            if tx.send_blocking(frame(f)).is_err() {
                return Ok(false);
            }
            any = true;
        }
        Ok(any)
    };
    let reading = std::thread::Builder::new()
        .name("apertiph-animation".into())
        .spawn(move || while pass().unwrap_or(false) {});
    if let Err(e) = reading {
        glib::g_warning!("apertiph", "no thread for an animation: {e}");
    }
    rx
}

/// Whether the file says at its start that it moves (an animated GIF, PNG or WebP). A GIF that
/// plays only once doesn't: `decode` finds out.
pub fn is_animated(path: &Path) -> bool {
    let Ok(mut file) = open(path) else { return false };
    match crate::folder::format_by_content(path) {
        Some(ImageFormat::Gif) => {
            // The loop count of those that repeat comes before the first frame.
            let mut start = vec![];
            let read = file.by_ref().take(2048).read_to_end(&mut start);
            read.is_ok() && start.windows(11).any(|w| w == b"NETSCAPE2.0")
        }
        Some(ImageFormat::Png) => png_limit(path)
            .and_then(|most| PngDecoder::with_limits(file, limits(most)).map_err(err))
            .is_ok_and(|d| d.is_apng().unwrap_or(false)),
        Some(ImageFormat::WebP) => WebPDecoder::new(file).is_ok_and(|d| d.has_animation()),
        _ => false,
    }
}

/// The format's name by the file's name, else its first bytes ("HEIC", "RAW (NEF)", "GIF"…), or None.
pub fn name_by_path(path: &Path) -> Option<&'static str> {
    let by_content = || crate::folder::format_by_content(path).map(format_name);
    let Some(ext) = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase) else {
        return by_content();
    };
    match ext.as_str() {
        "heic" | "heif" | "hif" => Some("HEIC"),
        "avif" => Some("AVIF"),
        _ if crate::raw::is_raw(path) => Some(raw_name(path)),
        _ => ImageFormat::from_path(path).ok().map(format_name).or_else(by_content),
    }
}

/// "RAW (NEF)" and so on, by the file's ending.
fn raw_name(path: &Path) -> &'static str {
    /// One a RAW ending, in the order of `raw::EXTENSIONS`.
    static NAMES: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
        crate::raw::EXTENSIONS.iter().map(|e| format!("RAW ({})", e.to_ascii_uppercase())).collect()
    });
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    crate::raw::EXTENSIONS.iter().position(|x| *x == ext).map_or("RAW", |i| NAMES[i].as_str())
}

/// The formats Apertiph reads through the image crate: each with its name, and the file ending its
/// files should have.
const FORMATS: &[(ImageFormat, &str, &str)] = &[
    (ImageFormat::Jpeg, "JPEG", "jpg"),
    (ImageFormat::Png, "PNG", "png"),
    (ImageFormat::WebP, "WebP", "webp"),
    (ImageFormat::Gif, "GIF", "gif"),
    (ImageFormat::Bmp, "BMP", "bmp"),
    (ImageFormat::Tiff, "TIFF", "tif"),
    (ImageFormat::Ico, "ICO", "ico"),
    (ImageFormat::Tga, "TGA", "tga"),
    (ImageFormat::Qoi, "QOI", "qoi"),
    (ImageFormat::Pnm, "PNM", "pnm"),
];

/// Whether Apertiph reads this format (through the image crate).
pub fn reads(format: ImageFormat) -> bool {
    FORMATS.iter().any(|f| f.0 == format)
}

/// The file ending a picture in this format should have ("jpg").
pub fn ending(format: ImageFormat) -> Option<&'static str> {
    FORMATS.iter().find(|f| f.0 == format).map(|f| f.2)
}

pub fn format_name(format: ImageFormat) -> &'static str {
    FORMATS.iter().find(|f| f.0 == format).map_or("other", |f| f.1)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Rgba};

    /// 16×8: red on the left half, blue on the right.
    pub fn halves() -> RgbaImage {
        RgbaImage::from_fn(16, 8, |x, _| if x < 8 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) })
    }

    fn reddish(p: &Rgba<u8>) -> bool {
        p[0] > 180 && p[2] < 80
    }

    fn blueish(p: &Rgba<u8>) -> bool {
        p[2] > 180 && p[0] < 80
    }

    /// Asks for `bytes` on a thread of its own, and waits until that stands in the queue. Its number
    /// goes to `served` when it gets them.
    fn ask(
        memory: &'static SharedMemory,
        served: &std::sync::mpsc::Sender<usize>,
        number: usize,
        bytes: u64,
        priority: Priority,
    ) {
        let (served, waiting_before) = (served.clone(), memory.lock().waiting.len());
        std::thread::spawn(move || {
            let _room = memory.wait_for(bytes, priority);
            served.send(number).unwrap();
        });
        while memory.lock().waiting.len() == waiting_before {
            std::thread::yield_now();
        }
    }

    fn new_memory() -> &'static SharedMemory {
        Box::leak(Box::new(SharedMemory::new()))
    }

    /// First come, first served, though a small one would fit beside those being decoded; and what
    /// the user waits for goes before the background.
    #[test]
    fn waiting_pictures_are_served_in_order() {
        let (memory, (served, order)) = (new_memory(), std::sync::mpsc::channel());
        let first = memory.wait_for(MAX_AT_ONCE / 2, Priority::Background);
        ask(memory, &served, 1, MAX_AT_ONCE, Priority::Background);
        ask(memory, &served, 2, 1, Priority::Background);
        ask(memory, &served, 3, MAX_AT_ONCE, Priority::UserWaits);
        let early = order.recv_timeout(std::time::Duration::from_millis(200));
        assert!(early.is_err(), "{early:?} didn't wait");
        drop((first, served));
        assert_eq!(order.iter().collect::<Vec<_>>(), [3, 1, 2]);
        assert_eq!(memory.lock().taken, 0);
    }

    /// However many the user goes through, the background gets its turn.
    #[test]
    fn no_picture_waits_for_ever() {
        let (memory, (served, order)) = (new_memory(), std::sync::mpsc::channel());
        let first = memory.wait_for(MAX_AT_ONCE, Priority::Background);
        ask(memory, &served, 0, MAX_AT_ONCE, Priority::Background);
        let ahead = HEAD_START as usize;
        for number in 1..=ahead + 5 {
            ask(memory, &served, number, MAX_AT_ONCE, Priority::UserWaits);
        }
        drop((first, served));
        let order: Vec<usize> = order.iter().collect();
        assert_eq!(order.iter().position(|&number| number == 0), Some(ahead - 1), "{order:?}");
    }

    #[test]
    fn still_formats() {
        let d = TempDir::new("formats");
        let img = DynamicImage::ImageRgba8(halves());
        for (ext, fmt) in [
            ("png", ImageFormat::Png),
            ("jpg", ImageFormat::Jpeg),
            ("webp", ImageFormat::WebP),
            ("bmp", ImageFormat::Bmp),
            ("tiff", ImageFormat::Tiff),
            ("tga", ImageFormat::Tga),
            ("qoi", ImageFormat::Qoi),
            ("gif", ImageFormat::Gif),
        ] {
            let p = d.path().join(format!("pic.{ext}"));
            let img =
                if fmt == ImageFormat::Jpeg { DynamicImage::ImageRgb8(img.to_rgb8()) } else { img.clone() };
            img.save_with_format(&p, fmt).unwrap();
            let out = decode(&p).unwrap_or_else(|e| panic!("{ext}: {e}"));
            assert_eq!(out.size(), (16, 8), "{ext}");
            assert_eq!(out.frames.len(), 1, "{ext}");
            assert_eq!(out.frames[0].delay_ms, 0, "{ext}");
            assert_eq!(out.format, Some(format_name(fmt)), "{ext}");
            assert!(reddish(out.frames[0].image.get_pixel(1, 1)), "{ext}");
            assert!(blueish(out.frames[0].image.get_pixel(14, 6)), "{ext}");
        }
    }

    /// Every format's ending is one Apertiph lists, and every RAW ending has its own name.
    #[test]
    fn format_table() {
        for (format, name, ending) in FORMATS {
            assert_eq!(format_name(*format), *name);
            assert!(crate::folder::EXTENSIONS.contains(ending), "{ending} isn't listed");
        }
        assert_eq!(raw_name(Path::new("a.NEF")), "RAW (NEF)");
        assert_eq!(raw_name(Path::new("a.x3f")), "RAW (X3F)");
        assert_eq!(raw_name(Path::new("a.zzz")), "RAW");
    }

    #[test]
    fn content_decides_not_the_name() {
        let d = TempDir::new("misnamed");
        let p = d.path().join("really-a-png.jpg");
        halves().save_with_format(&p, ImageFormat::Png).unwrap();
        assert_eq!(decode(&p).unwrap().format, Some("PNG"));
    }

    #[test]
    fn animated_gif() {
        let d = TempDir::new("gif");
        let p = d.path().join("anim.gif");
        {
            let mut enc = GifEncoder::new(File::create(&p).unwrap());
            let frames = [(Rgba([255, 0, 0, 255]), 50), (Rgba([0, 0, 255, 255]), 5)].map(|(c, ms)| {
                image::Frame::from_parts(
                    RgbaImage::from_pixel(4, 4, c),
                    0,
                    0,
                    Delay::from_numer_denom_ms(ms, 1),
                )
            });
            enc.encode_frames(frames).unwrap();
        }
        let out = decode(&p).unwrap();
        assert_eq!(out.frames.len(), 2);
        assert_eq!(out.frames[0].delay_ms, 50);
        assert_eq!(out.frames[1].delay_ms, 100); // 5 ms is slowed down
        assert!(blueish(out.frames[1].image.get_pixel(0, 0)));
    }

    /// A JPEG of `img` carrying the given EXIF fields.
    pub fn jpeg_with_exif(path: &Path, img: &RgbaImage, fields: &[exif::Field]) {
        let mut jpeg = vec![];
        DynamicImage::ImageRgba8(img.clone())
            .to_rgb8()
            .write_to(&mut std::io::Cursor::new(&mut jpeg), ImageFormat::Jpeg)
            .unwrap();
        let mut w = exif::experimental::Writer::new();
        for f in fields {
            w.push_field(f);
        }
        let mut tiff = std::io::Cursor::new(vec![]);
        w.write(&mut tiff, false).unwrap();
        let tiff = tiff.into_inner();
        let mut app1 = vec![0xFF, 0xE1];
        app1.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(&tiff);
        let mut out = jpeg[..2].to_vec(); // SOI
        out.extend(app1);
        out.extend_from_slice(&jpeg[2..]);
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn exif_orientation_is_applied() {
        let d = TempDir::new("orient");
        let p = d.path().join("turned.jpg");
        let f = exif::Field {
            tag: exif::Tag::Orientation,
            ifd_num: exif::In::PRIMARY,
            value: exif::Value::Short(vec![6]), // turn 90° clockwise to show
        };
        jpeg_with_exif(&p, &halves(), &[f]);
        let out = decode(&p).unwrap();
        assert_eq!(out.size(), (8, 16));
        // The left (red) half is now on top.
        assert!(reddish(out.frames[0].image.get_pixel(4, 2)));
        assert!(blueish(out.frames[0].image.get_pixel(4, 13)));
    }

    #[test]
    fn broken_file_is_an_error() {
        let d = TempDir::new("broken");
        let p = d.path().join("broken.png");
        std::fs::write(&p, b"\x89PNG\r\n\x1a\nnot really").unwrap();
        assert!(decode(&p).is_err());
        assert!(decode(&d.path().join("missing.png")).is_err());
    }

    /// A small file that claims `size`: a whole JPEG with its size changed.
    fn jpeg_claiming(path: &Path, w: u16, h: u16) {
        let mut jpeg = vec![];
        image::RgbImage::new(8, 8).write_to(&mut std::io::Cursor::new(&mut jpeg), ImageFormat::Jpeg).unwrap();
        let sof = jpeg.windows(2).position(|b| b == [0xFF, 0xC0]).unwrap();
        jpeg[sof + 5..sof + 7].copy_from_slice(&h.to_be_bytes());
        jpeg[sof + 7..sof + 9].copy_from_slice(&w.to_be_bytes());
        std::fs::write(path, jpeg).unwrap();
    }

    /// A GIF of `frames` frames that each change one pixel of a `w` × `h` picture.
    fn long_gif(path: &Path, w: u16, h: u16, frames: u8) {
        let mut d = b"GIF89a".to_vec();
        d.extend(w.to_le_bytes());
        d.extend(h.to_le_bytes());
        d.extend([0xF0, 0, 0, 0, 0, 0, 255, 255, 255]); // two colours
        for n in 0..frames {
            d.extend([0x21, 0xF9, 4, 4, 5, 0, 0, 0]); // stays; 50 ms
            d.push(0x2C);
            d.extend((n as u16).to_le_bytes());
            d.extend([0, 0, 1, 0, 1, 0, 0]);
            d.extend([2, 2, 0x4C, 1, 0]); // one pixel of colour 1
        }
        d.push(0x3B);
        std::fs::write(path, d).unwrap();
    }

    /// What a file claims isn't believed: no memory is taken for it, and the error says the size.
    #[test]
    fn a_picture_that_claims_too_much_is_refused() {
        let d = TempDir::new("claims");
        let (jpeg, ppm, gif) = (d.path().join("a.jpg"), d.path().join("a.ppm"), d.path().join("a.gif"));
        jpeg_claiming(&jpeg, 40_000, 40_000);
        std::fs::write(&ppm, b"P6 65000 65000 255\n123").unwrap();
        long_gif(&gif, 60_000, 60_000, 2);
        for p in [&jpeg, &ppm, &gif] {
            for e in [decode(p).err(), decode_first(p).err(), room_for_file(p).err()] {
                let e = e.unwrap_or_else(|| panic!("{} was read", p.display()));
                assert!(e.contains("000 × "), "{e}");
            }
            assert!(crate::thumbs::make(p, crate::thumbs::Size::Large).is_err());
        }
        assert!(matches!(crate::turn::turn_file(&jpeg, 1), Err(crate::turn::Error::Picture(_))));
    }

    /// A PNG of one pixel, or an animation of `frames` with lines of `width`, with a colour profile
    /// of so many zeros: they pack to a thousandth.
    fn png_with_profile(path: &Path, profile: usize, animation: Option<(u32, u32)>) {
        let (width, frames) = animation.unwrap_or((1, 0));
        let mut info = png::Info::with_size(width, 1);
        info.color_type = png::ColorType::Rgba;
        info.icc_profile = Some(vec![0; profile].into());
        let mut encoder = png::Encoder::with_info(File::create(path).unwrap(), info).unwrap();
        if frames > 0 {
            encoder.set_animated(frames, 0).unwrap();
        }
        let mut writer = encoder.write_header().unwrap();
        for _ in 0..frames.max(1) {
            writer.write_image_data(&vec![200; width as usize * 4]).unwrap();
        }
    }

    /// A colour profile that would take far more than the file does is left out; the picture is
    /// shown, and rotated with its profile.
    #[test]
    fn a_huge_colour_profile_is_left_out() {
        let d = TempDir::new("profile");
        let p = d.path().join("a.png");
        let profile_kept = |p: &Path| still_decoder(p).unwrap().icc_profile().unwrap().map(|data| data.len());
        png_with_profile(&p, 4 * MIB as usize, None);
        assert_eq!(profile_kept(&p), Some(4 * MIB as usize));
        png_with_profile(&p, 64 * MIB as usize, None);
        assert!(std::fs::metadata(&p).unwrap().len() < MIB);
        assert_eq!(profile_kept(&p), None);
        assert_eq!(decode(&p).unwrap().frames[0].image.as_raw(), &[200; 4]);
        crate::turn::turn_file(&p, 1).unwrap();
        assert!(std::fs::read(&p).unwrap().windows(4).any(|kind| kind == b"iCCP"));
        // An animation of many small, wide frames is read to its end.
        png_with_profile(&p, 64 * MIB as usize, Some((4000, 2000)));
        assert_eq!(decode(&p).unwrap().frames.len(), 2000);
    }

    /// Nor does it take the memory while the picture is read.
    #[test]
    fn a_huge_colour_profile_isnt_unpacked() {
        // (In a process of its own, for its memory; its files may be as large as they like.)
        let name = "decode::tests::a_huge_colour_profile_isnt_unpacked";
        crate::testutil::with_room_for(u64::MAX, name, || {
            let d = TempDir::new("profile-memory");
            let p = d.path().join("a.png");
            png_with_profile(&p, 200 * MIB as usize, None);
            let most_used = || {
                let status = std::fs::read_to_string("/proc/self/status").unwrap();
                let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
                line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() * 1024
            };
            // From here on.
            std::fs::write("/proc/self/clear_refs", "5").unwrap();
            let before = most_used();
            assert!(before < 100 * MIB, "{before}");
            assert!(!is_animated(&p));
            assert!(decode(&p).unwrap().colours.is_none());
            assert!(most_used() < before + 60 * MIB, "{} MiB", (most_used() - before) / MIB);
        });
    }

    /// The limits leave room for what cameras make: 151 megapixels, 16 bits a colour.
    #[test]
    fn a_big_cameras_picture_fits() {
        assert!(room_for(14_204, 10_652, 14_204 * 10_652 * 6, Priority::Background).is_ok());
        assert!(room_for(16_320, 12_240, 16_320 * 12_240 * 3, Priority::Background).is_ok());
        let d = TempDir::new("big");
        let p = d.path().join("a.png");
        image::GrayImage::new(12_000, 8_500).save(&p).unwrap();
        assert_eq!(decode(&p).unwrap().size(), (12_000, 8_500));
    }

    /// A long animation isn't kept whole, and still plays, to its end and from its start again.
    #[test]
    fn a_long_animation_is_read_while_it_plays() {
        let d = TempDir::new("long");
        let p = d.path().join("a.gif");
        long_gif(&p, 500, 500, 40); // 38 MiB of frames
        let out = read(&p, 10 * MIB, Priority::Background).unwrap();
        assert!(out.long && out.bytes() <= 10 * MIB, "{} bytes", out.bytes());
        assert_eq!(out.frames.len(), 1);
        assert_eq!(decode_first(&p).unwrap().0.dimensions(), (500, 500));
        let frames = play(p);
        for n in 0..45u32 {
            let f = frames.recv_blocking().unwrap();
            assert_eq!(f.delay_ms, 50);
            let lit = f.image.pixels().take(50).filter(|p| p[0] == 255).count() as u32;
            assert_eq!(lit, n % 40 + 1, "frame {n}");
        }
        // A short one is kept.
        let out = decode(&d.path().join("a.gif")).unwrap();
        assert_eq!((out.frames.len(), out.long), (40, false));
    }
}
