//! Turning a picture file into pixels, on a worker thread.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use crate::colour_profile::ColourProfile;
use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
use image::metadata::Orientation;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage};

const MIB: u64 = 1024 * 1024;

/// The most its decoder may take, for pixels as the file has them (151 megapixels of 16-bit RGB
/// are 870 MiB).
const MAX_DECODER: u64 = 2048 * MIB;
/// The most a frame of an animation may take: 67 megapixels, eight 4K screens.
const MAX_FRAME: u64 = 256 * MIB;
/// What a PNG may take besides its pixels and what its file holds as it is. This is for the colour
/// profile, which is packed: that of a small file could unpack to gigabytes. (Real ones are a few
/// MiB at most, and in the other formats they aren't packed.)
const MAX_PNG_PROFILE: u64 = 16 * MIB;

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
}

impl Decoded {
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

/// A limit for a decoder of the image crate, which counts what it takes itself.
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

/// Reads the whole picture: every frame of an animation, a still picture turned the way its
/// camera says (EXIF orientation).
pub fn decode(path: &Path) -> Result<Decoded, String> {
    // Those the image crate doesn't read: HEIC/AVIF (libheif), camera RAW (its preview, LibRaw).
    let still = |(image, colours), format| Decoded {
        frames: vec![Frame { image, delay_ms: 0 }],
        format: Some(format),
        colours,
    };
    if let Some(kind) = crate::heif::kind(path) {
        return crate::heif::decode(path).map(|img| still(img, kind));
    }
    if crate::raw::is_raw(path) {
        return crate::raw::decode(path).map(|img| still(img, raw_name(path)));
    }
    let reader = ImageReader::open(path).map_err(err)?.with_guessed_format().map_err(err)?;
    let image_format = reader.format();
    let format = image_format.map(format_name);
    let mut colours = None;
    let frames = match image_format {
        Some(ImageFormat::Gif) => Some(GifDecoder::new(open(path)?).map_err(err)?.into_frames()),
        Some(ImageFormat::Png) => {
            let png = |limit| PngDecoder::with_limits(open(path)?, limits(limit)).map_err(err);
            let mut first_look = png(png_limit(path)?)?;
            if first_look.is_apng().map_err(err)? {
                colours = profile_of(&mut first_look);
                let mut d = png(animated_png_limit(path, first_look.dimensions().0)?)?;
                // A frame is made of the one before and what changed: three buffers at most.
                d.set_limits(limits(3 * MAX_FRAME)).map_err(err)?;
                Some(d.apng().map_err(err)?.into_frames())
            } else {
                None
            }
        }
        Some(ImageFormat::WebP) => {
            let mut d = WebPDecoder::new(open(path)?).map_err(err)?;
            colours = profile_of(&mut d);
            if d.has_animation() { Some(d.into_frames()) } else { None }
        }
        _ => None,
    };
    if let Some(frames) = frames {
        let frames = frames
            .collect_frames()
            .map_err(err)?
            .into_iter()
            .map(|f| {
                let (n, d) = f.delay().numer_denom_ms();
                let ms = n.checked_div(d).unwrap_or(0);
                // Like browsers: a delay under 20 ms means "as fast as possible" and is slowed down.
                let delay_ms = if ms < 20 { 100 } else { ms };
                Frame { image: f.into_buffer(), delay_ms }
            })
            .collect::<Vec<_>>();
        if frames.is_empty() {
            return Err(t!("decode.no_frames"));
        }
        let still = frames.len() == 1;
        let frames =
            if still { frames.into_iter().map(|f| Frame { delay_ms: 0, ..f }).collect() } else { frames };
        return Ok(Decoded { frames, format, colours });
    }
    let mut decoder = still_decoder(path)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let colours = colours.or_else(|| profile_of(&mut decoder));
    let mut img = DynamicImage::from_decoder(decoder).map_err(err)?;
    img.apply_orientation(orientation);
    Ok(Decoded { frames: vec![Frame { image: img.into_rgba8(), delay_ms: 0 }], format, colours })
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

/// The formats Snaps reads through the image crate: each with its name, and the file ending its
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

/// Whether Snaps reads this format (through the image crate).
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

    /// Every format's ending is one Snaps lists, and every RAW ending has its own name.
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
}
