//! Decodes a picture file into pixels. The callers do it on a worker thread.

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

pub struct DecodedPicture {
    /// One frame for a still picture, several for an animation.
    pub frames: Vec<Frame>,
    /// The format's name ("JPEG", "HEIC", "RAW (NEF)"…).
    pub format: Option<&'static str>,
    /// The colour profile, if the file has one. The pixels are as in the file, not converted by it.
    pub colour_profile: Option<ColourProfile>,
    /// An animation too big to keep: `frames` has only the first frame, and `stream_animation` gives
    /// them all.
    pub is_long_animation: bool,
}

impl DecodedPicture {
    /// The memory its pixels take, in bytes.
    #[cfg(any(test, feature = "testing"))]
    pub fn memory_bytes(&self) -> u64 {
        self.frames.iter().map(|frame| frame.image.as_raw().len() as u64).sum()
    }

    pub fn size(&self) -> (u32, u32) {
        self.frames.first().map(|frame| frame.image.dimensions()).unwrap_or((0, 0))
    }
}

fn error_text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn open_buffered(path: &Path) -> Result<BufReader<File>, String> {
    File::open(path).map(BufReader::new).map_err(error_text)
}

// --- limits --------------------------------------------------------------------------------
//
// A file of a few bytes can claim to be a picture of any size, and nobody has to open it: a thumbnail
// is made of every file in a folder that is shown. So the memory a picture would take is counted
// first, from what its header says.

const MIB: u64 = 1024 * 1024;

/// The most a picture's pixels may take, at 4 bytes each: 268 megapixels. (The biggest cameras
/// give 151 megapixels, phones 200.)
const MAX_PIXEL_BYTES: u64 = 1024 * MIB;
/// The most a picture's decoder may take, for pixels in the file's own format (151 megapixels of
/// 16-bit RGB are 870 MiB).
const MAX_DECODER_BYTES: u64 = 2048 * MIB;
/// The most a frame of an animation may take: 67 megapixels, eight 4K screens.
const MAX_FRAME_BYTES: u64 = 256 * MIB;
/// An animation up to this size is kept whole; of a longer one the frames are read while it plays.
const MAX_KEPT_FRAMES_BYTES: u64 = 256 * MIB;
/// The most that all pictures being decoded at once may take together. The others wait in order.
const MAX_BYTES_AT_ONCE: u64 = 2048 * MIB;
/// The most a PNG may take in addition to its pixels and what its file holds. This is for the colour
/// profile, which is compressed: one in a small file could unpack to gigabytes. (Real ones are a few
/// MiB at most, and the other formats don't compress them.)
const MAX_PNG_PROFILE_BYTES: u64 = 16 * MIB;
/// About what a frame takes in addition to its pixels.
const FRAME_OVERHEAD_BYTES: u64 = 4096;

/// Pictures the user waits for go before those in the background, also when they come later. But fewer
/// than this many may pass one background picture: else it could wait for ever.
const MAX_OVERTAKING_PICTURES: u64 = 64;

/// Whether the user looks at an empty place until the picture is read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Priority {
    /// The viewer's pictures, and one being rotated.
    UserWaits,
    /// Thumbnails and exports.
    Background,
}

/// The memory that all pictures being decoded share.
struct DecodeMemory {
    queue: Mutex<MemoryQueue>,
    queue_changed: Condvar,
}

struct MemoryQueue {
    /// The memory that the pictures being decoded now take, counted from their headers.
    reserved_bytes: u64,
    /// How many pictures have asked for memory so far.
    request_count: u64,
    /// The pictures that wait, the next one first: (position in the queue, request number).
    waiting_requests: BTreeSet<(u64, u64)>,
}

static DECODE_MEMORY: DecodeMemory = DecodeMemory::new();

/// Memory reserved for decoding one picture. Dropping this gives it back.
pub struct ReservedMemory {
    memory: &'static DecodeMemory,
    bytes: u64,
}

impl Drop for ReservedMemory {
    fn drop(&mut self) {
        self.memory.lock_queue().reserved_bytes -= self.bytes;
        self.memory.queue_changed.notify_all();
    }
}

impl DecodeMemory {
    const fn new() -> DecodeMemory {
        let queue = MemoryQueue { reserved_bytes: 0, request_count: 0, waiting_requests: BTreeSet::new() };
        DecodeMemory { queue: Mutex::new(queue), queue_changed: Condvar::new() }
    }

    fn lock_queue(&self) -> std::sync::MutexGuard<'_, MemoryQueue> {
        crate::fsx::lock_mutex(&self.queue)
    }

    /// Waits until this request is first in the queue and `bytes` are free, and reserves them.
    fn reserve(&'static self, bytes: u64, priority: Priority) -> ReservedMemory {
        let mut queue = self.lock_queue();
        queue.request_count += 1;
        let request_number = queue.request_count;
        let queue_position = match priority {
            Priority::UserWaits => request_number,
            Priority::Background => request_number + MAX_OVERTAKING_PICTURES,
        };
        queue.waiting_requests.insert((queue_position, request_number));
        // A picture always goes if no other is being decoded. Only the first in the queue may go: if
        // small pictures could pass a big one, the big one might wait for ever.
        while queue.waiting_requests.first() != Some(&(queue_position, request_number))
            || (queue.reserved_bytes > 0 && queue.reserved_bytes + bytes > MAX_BYTES_AT_ONCE)
        {
            queue = self.queue_changed.wait(queue).unwrap_or_else(|e| e.into_inner());
        }
        queue.waiting_requests.remove(&(queue_position, request_number));
        queue.reserved_bytes += bytes;
        drop(queue);
        // There may be enough left for the next one too.
        self.queue_changed.notify_all();
        ReservedMemory { memory: self, bytes }
    }
}

fn pixel_bytes(w: u32, h: u32) -> u64 {
    (w as u64 * h as u64).saturating_mul(4)
}

fn too_large_error(w: u32, h: u32) -> String {
    t!("decode.too_large", width = w, height = h)
}

/// Waits until there is memory for a picture of this size, and reserves it. `decoder_bytes` is what
/// the decoder needs in addition to the pixels. An error if the picture is too large to decode at all.
pub fn reserve_memory(
    w: u32,
    h: u32,
    decoder_bytes: u64,
    priority: Priority,
) -> Result<ReservedMemory, String> {
    if pixel_bytes(w, h) > MAX_PIXEL_BYTES || decoder_bytes > MAX_DECODER_BYTES {
        return Err(too_large_error(w, h));
    }
    Ok(DECODE_MEMORY.reserve(pixel_bytes(w, h) + decoder_bytes, priority))
}

/// Limits for a decoder of the image crate, which counts its own memory.
fn memory_limits(max_bytes: u64) -> Limits {
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(max_bytes);
    limits
}

/// The most a PNG's decoder may take. It counts everything but the pixels. A colour profile that is too
/// large is left out, and the picture is still read.
fn max_png_decoder_bytes(path: &Path) -> Result<u64, String> {
    // The decoder holds the chunks (mostly texts) up to three times, in buffers that double as they grow.
    let chunk_bytes = std::fs::metadata(path).map_err(error_text)?.len().saturating_mul(4);
    Ok(chunk_bytes.saturating_add(MAX_PNG_PROFILE_BYTES).min(MAX_DECODER_BYTES))
}

/// The same for an animated PNG, whose decoder also counts a line of pixels for every frame.
fn max_animated_png_decoder_bytes(path: &Path, width: u32) -> Result<u64, String> {
    /// The bytes that even an empty frame has in the file.
    const SMALLEST_FRAME_BYTES: u64 = 54;
    let max_frame_count = std::fs::metadata(path).map_err(error_text)?.len() / SMALLEST_FRAME_BYTES;
    let line_bytes = max_frame_count.saturating_mul(width as u64 * 8);
    Ok(max_png_decoder_bytes(path)?.saturating_add(line_bytes).min(3 * MAX_FRAME_BYTES))
}

/// The decoder for a still picture. The file's contents decide which, not its name.
fn still_decoder(path: &Path) -> Result<impl ImageDecoder, String> {
    let mut reader =
        ImageReader::open(path).map_err(error_text)?.with_guessed_format().map_err(error_text)?;
    let max_bytes = if reader.format() == Some(ImageFormat::Png) {
        max_png_decoder_bytes(path)?
    } else {
        MAX_DECODER_BYTES
    };
    reader.limits(memory_limits(max_bytes));
    reader.into_decoder().map_err(error_text)
}

/// The ICC profile in the file, if it has one.
pub fn profile_of(decoder: &mut impl ImageDecoder) -> Option<ColourProfile> {
    decoder.icc_profile().ok().flatten().map(ColourProfile::Icc)
}

/// Reserves the memory for turning the picture at `path`.
pub fn reserve_memory_to_turn(path: &Path) -> Result<ReservedMemory, String> {
    let decoder = still_decoder(path)?;
    let (w, h) = decoder.dimensions();
    reserve_memory(w, h, decoder.total_bytes(), Priority::UserWaits)
}

// --- decoding ------------------------------------------------------------------------------

struct OpenAnimation {
    /// The size of every frame.
    frame_size: (u32, u32),
    colour_profile: Option<ColourProfile>,
    frames: Frames<'static>,
}

/// Opens the file as an animation. None for a still picture.
fn open_animation(path: &Path, format: Option<ImageFormat>) -> Result<Option<OpenAnimation>, String> {
    // A frame is made from the one before it and what changed: three buffers at most.
    let limits = memory_limits(3 * MAX_FRAME_BYTES);
    let (frame_size, colour_profile, frames) = match format {
        Some(ImageFormat::Gif) => {
            let mut decoder = GifDecoder::new(open_buffered(path)?).map_err(error_text)?;
            decoder.set_limits(limits).map_err(error_text)?;
            (decoder.dimensions(), None, decoder.into_frames())
        }
        Some(ImageFormat::Png) => {
            let open_png = |max_bytes| {
                PngDecoder::with_limits(open_buffered(path)?, self::memory_limits(max_bytes))
                    .map_err(error_text)
            };
            let mut probing_decoder = open_png(max_png_decoder_bytes(path)?)?;
            if !probing_decoder.is_apng().map_err(error_text)? {
                return Ok(None);
            }
            let colour_profile = profile_of(&mut probing_decoder);
            let mut decoder =
                open_png(max_animated_png_decoder_bytes(path, probing_decoder.dimensions().0)?)?;
            decoder.set_limits(limits).map_err(error_text)?;
            (decoder.dimensions(), colour_profile, decoder.apng().map_err(error_text)?.into_frames())
        }
        Some(ImageFormat::WebP) => {
            let mut decoder = WebPDecoder::new(open_buffered(path)?).map_err(error_text)?;
            if !decoder.has_animation() {
                return Ok(None);
            }
            (decoder.dimensions(), profile_of(&mut decoder), decoder.into_frames())
        }
        _ => return Ok(None),
    };
    if pixel_bytes(frame_size.0, frame_size.1) > MAX_FRAME_BYTES {
        return Err(too_large_error(frame_size.0, frame_size.1));
    }
    Ok(Some(OpenAnimation { frame_size, colour_profile, frames }))
}

fn convert_frame(frame: image::Frame) -> Frame {
    let (numerator, denominator) = frame.delay().numer_denom_ms();
    let file_delay_ms = numerator.checked_div(denominator).unwrap_or(0);
    // Like browsers: a delay under 20 ms means "as fast as possible" and is slowed down.
    let delay_ms = if file_delay_ms < 20 { 100 } else { file_delay_ms };
    Frame { image: frame.into_buffer(), delay_ms }
}

/// Reads the whole picture. An animation gives all its frames, or only the first if it is long
/// (see [`Decoded::is_long_animation`]). A still picture is turned as its EXIF orientation says.
pub fn decode(path: &Path) -> Result<DecodedPicture, String> {
    decode_with_limit(path, MAX_KEPT_FRAMES_BYTES, Priority::UserWaits)
}

/// Reads the picture (of an animation only the first frame) and what the file says of its colours.
pub fn decode_first_frame(path: &Path) -> Result<(RgbaImage, Option<ColourProfile>), String> {
    let DecodedPicture { frames, colour_profile, .. } = decode_with_limit(path, 0, Priority::Background)?;
    let first_frame = frames.into_iter().next().ok_or_else(|| t!("decode.no_frames"))?;
    Ok((first_frame.image, colour_profile))
}

/// `max_kept_bytes`: the most an animation's frames may take. If they take more, only the first is given.
fn decode_with_limit(path: &Path, max_kept_bytes: u64, priority: Priority) -> Result<DecodedPicture, String> {
    // Formats the image crate doesn't read: HEIC/AVIF (libheif) and camera RAW (LibRaw gives its preview).
    let still_picture = |(image, colour_profile), format| DecodedPicture {
        frames: vec![Frame { image, delay_ms: 0 }],
        format,
        colour_profile,
        is_long_animation: false,
    };
    if let Some(format) = crate::heif::format_name(path) {
        return crate::heif::decode(path, priority)
            .map(|image_and_colours| still_picture(image_and_colours, Some(format)));
    }
    if crate::raw::is_raw(path) {
        return crate::raw::decode(path, priority)
            .map(|image_and_colours| still_picture(image_and_colours, Some(raw_format_name(path))));
    }
    let image_format =
        ImageReader::open(path).map_err(error_text)?.with_guessed_format().map_err(error_text)?.format();
    let format = image_format.map(format_name);
    if let Some(OpenAnimation { frame_size: (w, h), colour_profile, frames: all_frames }) =
        open_animation(path, image_format)?
    {
        let frame_bytes = pixel_bytes(w, h) + FRAME_OVERHEAD_BYTES;
        let _reserved_memory = reserve_memory(w, h, max_kept_bytes.max(2 * frame_bytes), priority)?;
        let mut frames: Vec<Frame> = vec![];
        let mut is_long_animation = false;
        for frame in all_frames {
            if !frames.is_empty() && (frames.len() as u64 + 1) * frame_bytes > max_kept_bytes {
                is_long_animation = true;
                frames.truncate(1);
                break;
            }
            frames.push(convert_frame(frame.map_err(error_text)?));
        }
        match frames.as_mut_slice() {
            [] => return Err(t!("decode.no_frames")),
            [only_frame] if !is_long_animation => only_frame.delay_ms = 0,
            _ => {}
        }
        return Ok(DecodedPicture { frames, format, colour_profile, is_long_animation });
    }
    let mut decoder = still_decoder(path)?;
    let (w, h) = decoder.dimensions();
    let _reserved_memory = reserve_memory(w, h, decoder.total_bytes(), priority)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let colour_profile = profile_of(&mut decoder);
    let mut image = DynamicImage::from_decoder(decoder).map_err(error_text)?;
    image.apply_orientation(orientation);
    Ok(still_picture((image.into_rgba8(), colour_profile), format))
}

/// Gives the frames of a long animation, over and over. A thread of its own reads them, one frame ahead
/// of what has been received. It ends when the receiver is dropped.
pub fn stream_animation(path: PathBuf) -> async_channel::Receiver<Frame> {
    let (frame_sender, frame_receiver) = async_channel::bounded(1);
    let send_all_frames = move || -> Result<bool, String> {
        let format = crate::folder::format_by_content(&path);
        let mut has_sent_any = false;
        for frame in open_animation(&path, format)?.into_iter().flat_map(|animation| animation.frames) {
            // A file cut off in the middle plays as far as it goes.
            let Ok(frame) = frame else { break };
            if frame_sender.send_blocking(convert_frame(frame)).is_err() {
                return Ok(false);
            }
            has_sent_any = true;
        }
        Ok(has_sent_any)
    };
    let thread = std::thread::Builder::new()
        .name("apertiph-animation".into())
        .spawn(move || while send_all_frames().unwrap_or(false) {});
    if let Err(e) = thread {
        glib::g_warning!("apertiph", "no thread for an animation: {e}");
    }
    frame_receiver
}

/// Whether the start of the file says that it is animated (GIF, PNG or WebP). A GIF that plays only
/// once doesn't say so there; only `decode` finds that out.
pub fn is_animated(path: &Path) -> bool {
    let Ok(mut file) = open_buffered(path) else { return false };
    match crate::folder::format_by_content(path) {
        Some(ImageFormat::Gif) => {
            // The loop count of a GIF that repeats comes before its first frame.
            let mut first_bytes = vec![];
            let read_result = file.by_ref().take(2048).read_to_end(&mut first_bytes);
            read_result.is_ok() && first_bytes.windows(11).any(|window| window == b"NETSCAPE2.0")
        }
        Some(ImageFormat::Png) => max_png_decoder_bytes(path)
            .and_then(|max_bytes| PngDecoder::with_limits(file, memory_limits(max_bytes)).map_err(error_text))
            .is_ok_and(|decoder| decoder.is_apng().unwrap_or(false)),
        Some(ImageFormat::WebP) => WebPDecoder::new(file).is_ok_and(|decoder| decoder.has_animation()),
        _ => false,
    }
}

/// The name of the file's format ("HEIC", "RAW (NEF)", "GIF"…), by the file's extension, else by its
/// first bytes. None if neither is known.
pub fn format_name_of_file(path: &Path) -> Option<&'static str> {
    let name_by_content = || crate::folder::format_by_content(path).map(format_name);
    let Some(extension) =
        path.extension().and_then(|extension| extension.to_str()).map(str::to_ascii_lowercase)
    else {
        return name_by_content();
    };
    match extension.as_str() {
        "heic" | "heif" | "hif" => Some("HEIC"),
        "avif" => Some("AVIF"),
        _ if crate::raw::is_raw(path) => Some(raw_format_name(path)),
        _ => ImageFormat::from_path(path).ok().map(format_name).or_else(name_by_content),
    }
}

/// "RAW (NEF)" and so on, by the file's extension.
fn raw_format_name(path: &Path) -> &'static str {
    /// One name for each extension in `raw::EXTENSIONS`, in the same order.
    static NAMES: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
        crate::raw::EXTENSIONS
            .iter()
            .map(|extension| format!("RAW ({})", extension.to_ascii_uppercase()))
            .collect()
    });
    let extension =
        path.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_ascii_lowercase();
    crate::raw::EXTENSIONS.iter().position(|known| *known == extension).map_or("RAW", |i| NAMES[i].as_str())
}

/// The formats Apertiph reads through the image crate: (format, its name, the extension its files
/// should have).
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
pub fn can_read_format(format: ImageFormat) -> bool {
    FORMATS.iter().any(|entry| entry.0 == format)
}

/// The extension that a file in this format should have ("jpg").
pub fn extension_of(format: ImageFormat) -> Option<&'static str> {
    FORMATS.iter().find(|entry| entry.0 == format).map(|entry| entry.2)
}

pub fn format_name(format: ImageFormat) -> &'static str {
    FORMATS.iter().find(|entry| entry.0 == format).map_or("other", |entry| entry.1)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Rgba};

    /// 16×8: red on the left half, blue on the right.
    pub fn red_and_blue_halves() -> RgbaImage {
        RgbaImage::from_fn(16, 8, |x, _| if x < 8 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) })
    }

    fn is_reddish(pixel: &Rgba<u8>) -> bool {
        pixel[0] > 180 && pixel[2] < 80
    }

    fn is_blueish(pixel: &Rgba<u8>) -> bool {
        pixel[2] > 180 && pixel[0] < 80
    }

    /// Asks for `bytes` on a thread of its own, and waits until the request is in the queue. When it gets
    /// them, it sends its `number` to `served_sender`.
    fn request_memory(
        memory: &'static DecodeMemory,
        served_sender: &std::sync::mpsc::Sender<usize>,
        number: usize,
        bytes: u64,
        priority: Priority,
    ) {
        let (served_sender, waiting_before) =
            (served_sender.clone(), memory.lock_queue().waiting_requests.len());
        std::thread::spawn(move || {
            let _reserved_memory = memory.reserve(bytes, priority);
            served_sender.send(number).unwrap();
        });
        while memory.lock_queue().waiting_requests.len() == waiting_before {
            std::thread::yield_now();
        }
    }

    fn new_memory() -> &'static DecodeMemory {
        Box::leak(Box::new(DecodeMemory::new()))
    }

    /// The order is kept, though a small picture would fit beside those being decoded; and what the user
    /// waits for goes before the background.
    #[test]
    fn waiting_pictures_are_served_in_order() {
        let (memory, (served_sender, served_receiver)) = (new_memory(), std::sync::mpsc::channel());
        let first_reservation = memory.reserve(MAX_BYTES_AT_ONCE / 2, Priority::Background);
        request_memory(memory, &served_sender, 1, MAX_BYTES_AT_ONCE, Priority::Background);
        request_memory(memory, &served_sender, 2, 1, Priority::Background);
        request_memory(memory, &served_sender, 3, MAX_BYTES_AT_ONCE, Priority::UserWaits);
        let early_answer = served_receiver.recv_timeout(std::time::Duration::from_millis(200));
        assert!(early_answer.is_err(), "{early_answer:?} didn't wait");
        drop((first_reservation, served_sender));
        assert_eq!(served_receiver.iter().collect::<Vec<_>>(), [3, 1, 2]);
        assert_eq!(memory.lock_queue().reserved_bytes, 0);
    }

    /// However many the user goes through, the background gets its turn.
    #[test]
    fn no_picture_waits_for_ever() {
        let (memory, (served_sender, served_receiver)) = (new_memory(), std::sync::mpsc::channel());
        let first_reservation = memory.reserve(MAX_BYTES_AT_ONCE, Priority::Background);
        request_memory(memory, &served_sender, 0, MAX_BYTES_AT_ONCE, Priority::Background);
        let max_overtaking = MAX_OVERTAKING_PICTURES as usize;
        for number in 1..=max_overtaking + 5 {
            request_memory(memory, &served_sender, number, MAX_BYTES_AT_ONCE, Priority::UserWaits);
        }
        drop((first_reservation, served_sender));
        let served_order: Vec<usize> = served_receiver.iter().collect();
        assert_eq!(
            served_order.iter().position(|&number| number == 0),
            Some(max_overtaking - 1),
            "{served_order:?}"
        );
    }

    #[test]
    fn still_formats() {
        let temp_dir = TempDir::new("formats");
        let image = DynamicImage::ImageRgba8(red_and_blue_halves());
        for (extension, format) in [
            ("png", ImageFormat::Png),
            ("jpg", ImageFormat::Jpeg),
            ("webp", ImageFormat::WebP),
            ("bmp", ImageFormat::Bmp),
            ("tiff", ImageFormat::Tiff),
            ("tga", ImageFormat::Tga),
            ("qoi", ImageFormat::Qoi),
            ("gif", ImageFormat::Gif),
        ] {
            let path = temp_dir.path().join(format!("pic.{extension}"));
            let image = if format == ImageFormat::Jpeg {
                DynamicImage::ImageRgb8(image.to_rgb8())
            } else {
                image.clone()
            };
            image.save_with_format(&path, format).unwrap();
            let decoded = decode(&path).unwrap_or_else(|e| panic!("{extension}: {e}"));
            assert_eq!(decoded.size(), (16, 8), "{extension}");
            assert_eq!(decoded.frames.len(), 1, "{extension}");
            assert_eq!(decoded.frames[0].delay_ms, 0, "{extension}");
            assert_eq!(decoded.format, Some(format_name(format)), "{extension}");
            assert!(is_reddish(decoded.frames[0].image.get_pixel(1, 1)), "{extension}");
            assert!(is_blueish(decoded.frames[0].image.get_pixel(14, 6)), "{extension}");
        }
    }

    /// The extension of every format is one Apertiph lists, and every RAW extension has its own name.
    #[test]
    fn format_table() {
        for (format, name, extension) in FORMATS {
            assert_eq!(format_name(*format), *name);
            assert!(crate::folder::PICTURE_EXTENSIONS.contains(extension), "{extension} isn't listed");
        }
        assert_eq!(raw_format_name(Path::new("a.NEF")), "RAW (NEF)");
        assert_eq!(raw_format_name(Path::new("a.x3f")), "RAW (X3F)");
        assert_eq!(raw_format_name(Path::new("a.zzz")), "RAW");
    }

    #[test]
    fn content_decides_not_the_name() {
        let temp_dir = TempDir::new("misnamed");
        let path = temp_dir.path().join("really-a-png.jpg");
        red_and_blue_halves().save_with_format(&path, ImageFormat::Png).unwrap();
        assert_eq!(decode(&path).unwrap().format, Some("PNG"));
    }

    #[test]
    fn animated_gif() {
        let temp_dir = TempDir::new("gif");
        let path = temp_dir.path().join("anim.gif");
        {
            let mut encoder = GifEncoder::new(File::create(&path).unwrap());
            let frames =
                [(Rgba([255, 0, 0, 255]), 50), (Rgba([0, 0, 255, 255]), 5)].map(|(colour, delay_ms)| {
                    image::Frame::from_parts(
                        RgbaImage::from_pixel(4, 4, colour),
                        0,
                        0,
                        Delay::from_numer_denom_ms(delay_ms, 1),
                    )
                });
            encoder.encode_frames(frames).unwrap();
        }
        let decoded = decode(&path).unwrap();
        assert_eq!(decoded.frames.len(), 2);
        assert_eq!(decoded.frames[0].delay_ms, 50);
        assert_eq!(decoded.frames[1].delay_ms, 100); // 5 ms is slowed down
        assert!(is_blueish(decoded.frames[1].image.get_pixel(0, 0)));
    }

    /// Writes a JPEG of `image` with the given EXIF fields.
    pub fn write_jpeg_with_exif(path: &Path, image: &RgbaImage, fields: &[exif::Field]) {
        let mut jpeg = vec![];
        DynamicImage::ImageRgba8(image.clone())
            .to_rgb8()
            .write_to(&mut std::io::Cursor::new(&mut jpeg), ImageFormat::Jpeg)
            .unwrap();
        let mut writer = exif::experimental::Writer::new();
        for field in fields {
            writer.push_field(field);
        }
        let mut tiff = std::io::Cursor::new(vec![]);
        writer.write(&mut tiff, false).unwrap();
        let tiff = tiff.into_inner();
        let mut app1 = vec![0xFF, 0xE1];
        app1.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(&tiff);
        let mut file_bytes = jpeg[..2].to_vec(); // SOI
        file_bytes.extend(app1);
        file_bytes.extend_from_slice(&jpeg[2..]);
        std::fs::write(path, file_bytes).unwrap();
    }

    #[test]
    fn exif_orientation_is_applied() {
        let temp_dir = TempDir::new("orient");
        let path = temp_dir.path().join("turned.jpg");
        let field = exif::Field {
            tag: exif::Tag::Orientation,
            ifd_num: exif::In::PRIMARY,
            value: exif::Value::Short(vec![6]), // turn 90° clockwise to show
        };
        write_jpeg_with_exif(&path, &red_and_blue_halves(), &[field]);
        let decoded = decode(&path).unwrap();
        assert_eq!(decoded.size(), (8, 16));
        // The left (red) half is now on top.
        assert!(is_reddish(decoded.frames[0].image.get_pixel(4, 2)));
        assert!(is_blueish(decoded.frames[0].image.get_pixel(4, 13)));
    }

    #[test]
    fn broken_file_is_an_error() {
        let temp_dir = TempDir::new("broken");
        let path = temp_dir.path().join("broken.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nnot really").unwrap();
        assert!(decode(&path).is_err());
        assert!(decode(&temp_dir.path().join("missing.png")).is_err());
    }

    /// Writes a small file that claims to be `w` × `h`: a whole JPEG with its size changed.
    fn write_jpeg_claiming(path: &Path, w: u16, h: u16) {
        let mut jpeg = vec![];
        image::RgbImage::new(8, 8).write_to(&mut std::io::Cursor::new(&mut jpeg), ImageFormat::Jpeg).unwrap();
        let frame_header_start = jpeg.windows(2).position(|bytes| bytes == [0xFF, 0xC0]).unwrap();
        jpeg[frame_header_start + 5..frame_header_start + 7].copy_from_slice(&h.to_be_bytes());
        jpeg[frame_header_start + 7..frame_header_start + 9].copy_from_slice(&w.to_be_bytes());
        std::fs::write(path, jpeg).unwrap();
    }

    /// Writes a GIF of `frame_count` frames that each change one pixel of a `w` × `h` picture.
    fn write_long_gif(path: &Path, w: u16, h: u16, frame_count: u8) {
        let mut gif = b"GIF89a".to_vec();
        gif.extend(w.to_le_bytes());
        gif.extend(h.to_le_bytes());
        gif.extend([0xF0, 0, 0, 0, 0, 0, 255, 255, 255]); // two colours
        for frame_number in 0..frame_count {
            gif.extend([0x21, 0xF9, 4, 4, 5, 0, 0, 0]); // stays; 50 ms
            gif.push(0x2C);
            gif.extend((frame_number as u16).to_le_bytes());
            gif.extend([0, 0, 1, 0, 1, 0, 0]);
            gif.extend([2, 2, 0x4C, 1, 0]); // one pixel of colour 1
        }
        gif.push(0x3B);
        std::fs::write(path, gif).unwrap();
    }

    /// A file that claims to be huge gets no memory, and the error gives the size.
    #[test]
    fn a_picture_that_claims_too_much_is_refused() {
        let temp_dir = TempDir::new("claims");
        let (jpeg_path, ppm_path, gif_path) =
            (temp_dir.path().join("a.jpg"), temp_dir.path().join("a.ppm"), temp_dir.path().join("a.gif"));
        write_jpeg_claiming(&jpeg_path, 40_000, 40_000);
        std::fs::write(&ppm_path, b"P6 65000 65000 255\n123").unwrap();
        write_long_gif(&gif_path, 60_000, 60_000, 2);
        for path in [&jpeg_path, &ppm_path, &gif_path] {
            for error in
                [decode(path).err(), decode_first_frame(path).err(), reserve_memory_to_turn(path).err()]
            {
                let error = error.unwrap_or_else(|| panic!("{} was read", path.display()));
                assert!(error.contains("000 × "), "{error}");
            }
            assert!(crate::thumbnails::make(path, crate::thumbnails::Size::Large).is_err());
        }
        assert!(matches!(crate::turn::turn_file(&jpeg_path, 1), Err(crate::turn::Error::BadPicture(_))));
    }

    /// Writes a PNG of one pixel, or an animation of `frame_count` frames of one line, `width` pixels wide.
    /// Its colour profile is `profile_len` zeros, which compress to a thousandth.
    fn write_png_with_profile(path: &Path, profile_len: usize, animation: Option<(u32, u32)>) {
        let (width, frame_count) = animation.unwrap_or((1, 0));
        let mut info = png::Info::with_size(width, 1);
        info.color_type = png::ColorType::Rgba;
        info.icc_profile = Some(vec![0; profile_len].into());
        let mut encoder = png::Encoder::with_info(File::create(path).unwrap(), info).unwrap();
        if frame_count > 0 {
            encoder.set_animated(frame_count, 0).unwrap();
        }
        let mut writer = encoder.write_header().unwrap();
        for _ in 0..frame_count.max(1) {
            writer.write_image_data(&vec![200; width as usize * 4]).unwrap();
        }
    }

    /// A colour profile that would take far more memory than the file does is left out. The picture is
    /// still shown, and keeps its profile when it is turned.
    #[test]
    fn a_huge_colour_profile_is_left_out() {
        let temp_dir = TempDir::new("profile");
        let path = temp_dir.path().join("a.png");
        let kept_profile_len =
            |path: &Path| still_decoder(path).unwrap().icc_profile().unwrap().map(|profile| profile.len());
        write_png_with_profile(&path, 4 * MIB as usize, None);
        assert_eq!(kept_profile_len(&path), Some(4 * MIB as usize));
        write_png_with_profile(&path, 64 * MIB as usize, None);
        assert!(std::fs::metadata(&path).unwrap().len() < MIB);
        assert_eq!(kept_profile_len(&path), None);
        assert_eq!(decode(&path).unwrap().frames[0].image.as_raw(), &[200; 4]);
        crate::turn::turn_file(&path, 1).unwrap();
        assert!(std::fs::read(&path).unwrap().windows(4).any(|window| window == b"iCCP"));
        // An animation of many small, wide frames is read to its end.
        write_png_with_profile(&path, 64 * MIB as usize, Some((4000, 2000)));
        assert_eq!(decode(&path).unwrap().frames.len(), 2000);
    }

    /// Nor does the profile take the memory while the picture is read.
    #[test]
    fn a_huge_colour_profile_isnt_unpacked() {
        // (In a process of its own, so that only its memory is measured. Its files may be any size.)
        let test_name = "decode::tests::a_huge_colour_profile_isnt_unpacked";
        crate::testutil::run_with_file_size_limit(u64::MAX, test_name, || {
            let temp_dir = TempDir::new("profile-memory");
            let path = temp_dir.path().join("a.png");
            write_png_with_profile(&path, 200 * MIB as usize, None);
            let peak_memory = || {
                let status = std::fs::read_to_string("/proc/self/status").unwrap();
                let line = status.lines().find(|line| line.starts_with("VmHWM:")).unwrap();
                line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() * 1024
            };
            // Measures the peak from here on.
            std::fs::write("/proc/self/clear_refs", "5").unwrap();
            let peak_before = peak_memory();
            assert!(peak_before < 100 * MIB, "{peak_before}");
            assert!(!is_animated(&path));
            assert!(decode(&path).unwrap().colour_profile.is_none());
            assert!(peak_memory() < peak_before + 60 * MIB, "{} MiB", (peak_memory() - peak_before) / MIB);
        });
    }

    /// The limits leave room for what cameras make: 151 megapixels, 16 bits a colour.
    #[test]
    fn a_big_cameras_picture_fits() {
        assert!(reserve_memory(14_204, 10_652, 14_204 * 10_652 * 6, Priority::Background).is_ok());
        assert!(reserve_memory(16_320, 12_240, 16_320 * 12_240 * 3, Priority::Background).is_ok());
        let temp_dir = TempDir::new("big");
        let path = temp_dir.path().join("a.png");
        image::GrayImage::new(12_000, 8_500).save(&path).unwrap();
        assert_eq!(decode(&path).unwrap().size(), (12_000, 8_500));
    }

    /// A long animation isn't kept whole, and still plays, to its end and from its start again.
    #[test]
    fn a_long_animation_is_read_while_it_plays() {
        let temp_dir = TempDir::new("long");
        let path = temp_dir.path().join("a.gif");
        write_long_gif(&path, 500, 500, 40); // 38 MiB of frames
        let decoded = decode_with_limit(&path, 10 * MIB, Priority::Background).unwrap();
        assert!(
            decoded.is_long_animation && decoded.memory_bytes() <= 10 * MIB,
            "{} bytes",
            decoded.memory_bytes()
        );
        assert_eq!(decoded.frames.len(), 1);
        assert_eq!(decode_first_frame(&path).unwrap().0.dimensions(), (500, 500));
        let frames = stream_animation(path);
        for frame_number in 0..45u32 {
            let frame = frames.recv_blocking().unwrap();
            assert_eq!(frame.delay_ms, 50);
            let lit_pixels = frame.image.pixels().take(50).filter(|pixel| pixel[0] == 255).count() as u32;
            assert_eq!(lit_pixels, frame_number % 40 + 1, "frame {frame_number}");
        }
        // A short one is kept.
        let decoded = decode(&temp_dir.path().join("a.gif")).unwrap();
        assert_eq!((decoded.frames.len(), decoded.is_long_animation), (40, false));
    }
}
