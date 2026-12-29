//! Camera RAW files. Apertiph shows the preview that the camera put in them (a JPEG, mostly full size),
//! read through the system's LibRaw (LGPL-2.1 or CDDL-1.0, linked as a shared library). Developing the
//! raw data itself is left to programs such as darktable and RawTherapee. No GTK here.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::path::Path;

use image::{DynamicImage, ImageDecoder, RgbaImage};

use crate::colour_profile::ColourProfile;
use crate::decode::Priority;

/// File name extensions of camera RAW files.
pub const EXTENSIONS: &[&str] = &[
    "3fr", "arw", "cr2", "cr3", "crw", "dcr", "dng", "erf", "iiq", "kdc", "mef", "mos", "mrw", "nef", "nrw",
    "orf", "pef", "raf", "rw2", "rwl", "sr2", "srf", "srw", "x3f",
];

pub fn is_raw(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(extension)))
}

/// What `libraw_dcraw_make_mem_thumb` gives (libraw_processed_image_t).
#[repr(C)]
struct ProcessedImage {
    kind: c_int,
    height: u16,
    width: u16,
    colors: u16,
    bits: u16,
    data_size: c_uint,
    data: [u8; 1],
}

const IMAGE_JPEG: c_int = 1;
const IMAGE_BITMAP: c_int = 2;

#[link(name = "raw")]
unsafe extern "C" {
    fn libraw_init(flags: c_uint) -> *mut c_void;
    fn libraw_open_file(data: *mut c_void, file: *const c_char) -> c_int;
    fn libraw_unpack_thumb(data: *mut c_void) -> c_int;
    fn libraw_dcraw_make_mem_thumb(data: *mut c_void, errc: *mut c_int) -> *mut ProcessedImage;
    fn libraw_dcraw_clear_mem(img: *mut ProcessedImage);
    fn libraw_close(data: *mut c_void);
    fn libraw_strerror(errc: c_int) -> *const c_char;
    fn libraw_get_iparams(data: *mut c_void) -> *const IParams;
    fn libraw_get_imgother(data: *mut c_void) -> *const ImgOther;
}

/// The start of libraw_iparams_t (only read through LibRaw's pointer, never made here).
#[repr(C)]
struct IParams {
    guard: [c_char; 4],
    make: [c_char; 64],
    model: [c_char; 64],
}

/// The start of libraw_imgother_t.
#[repr(C)]
struct ImgOther {
    iso_speed: f32,
    shutter: f32,
    aperture: f32,
    focal_len: f32,
    timestamp: i64,
}

/// What LibRaw reads about how the picture was taken, for RAWs the EXIF reader can't read (RAF, CR3…).
#[derive(Debug, Default)]
pub struct RawFacts {
    /// Unix seconds (LibRaw reads the camera's time as local time).
    pub taken_at: Option<i64>,
    pub make: String,
    pub model: String,
    pub iso: Option<f32>,
    /// Seconds.
    pub exposure_seconds: Option<f32>,
    pub aperture: Option<f32>,
    /// Millimetres.
    pub focal_length: Option<f32>,
}

fn c_text(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars.iter().take_while(|&&byte| byte != 0).map(|&byte| byte as u8).collect();
    String::from_utf8_lossy(&bytes).trim().to_string()
}

/// Reads the camera's facts through LibRaw, from the file's header (no picture data is read).
pub fn read_facts(path: &Path) -> Option<RawFacts> {
    let c_path = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: as in `read_preview`; the structs are only read, through LibRaw's own pointers, while
    // the handle is open.
    unsafe {
        let libraw = libraw_init(0);
        if libraw.is_null() {
            return None;
        }
        let facts = (libraw_open_file(libraw, c_path.as_ptr()) == 0).then(|| {
            let picture_params = &*libraw_get_iparams(libraw);
            let shot_params = &*libraw_get_imgother(libraw);
            let if_known = |value: f32| (value > 0.0 && value.is_finite()).then_some(value);
            RawFacts {
                taken_at: (shot_params.timestamp > 0).then_some(shot_params.timestamp),
                make: c_text(&picture_params.make),
                model: c_text(&picture_params.model),
                iso: if_known(shot_params.iso_speed),
                exposure_seconds: if_known(shot_params.shutter),
                aperture: if_known(shot_params.aperture),
                focal_length: if_known(shot_params.focal_len),
            }
        });
        libraw_close(libraw);
        facts
    }
}

fn libraw_error(code: c_int) -> String {
    // SAFETY: LibRaw returns a static string for every code.
    unsafe { CStr::from_ptr(libraw_strerror(code)) }.to_string_lossy().into_owned()
}

/// The camera's preview, as LibRaw gives it (mostly the biggest one): JPEG bytes or RGB pixels.
enum Preview {
    Jpeg(Vec<u8>),
    Rgb { width: u32, height: u32, data: Vec<u8> },
}

fn read_preview(path: &Path) -> Result<Preview, String> {
    let c_path = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: one handle, used on this thread only and closed on every way out; the processed
    // picture is copied out before LibRaw frees it.
    unsafe {
        let libraw = libraw_init(0);
        if libraw.is_null() {
            return Err(t!("decode.libraw_start"));
        }
        let result = (|| {
            let code = libraw_open_file(libraw, c_path.as_ptr());
            if code != 0 {
                return Err(libraw_error(code));
            }
            let code = libraw_unpack_thumb(libraw);
            if code != 0 {
                return Err(t!("decode.no_preview", error = libraw_error(code)));
            }
            let mut code = 0;
            let image_ptr = libraw_dcraw_make_mem_thumb(libraw, &mut code);
            if image_ptr.is_null() {
                return Err(libraw_error(code));
            }
            let image = &*image_ptr;
            let bytes = std::slice::from_raw_parts(image.data.as_ptr(), image.data_size as usize).to_vec();
            let preview = match image.kind {
                IMAGE_JPEG => Ok(Preview::Jpeg(bytes)),
                IMAGE_BITMAP if image.colors == 3 && image.bits == 8 => {
                    Ok(Preview::Rgb { width: image.width as u32, height: image.height as u32, data: bytes })
                }
                _ => Err(t!("decode.preview_form")),
            };
            libraw_dcraw_clear_mem(image_ptr);
            preview
        })();
        libraw_close(libraw);
        result
    }
}

/// The orientation in the RAW file itself (TIFF-based RAWs), for a preview that has none of its own.
fn raw_orientation(path: &Path) -> Option<image::metadata::Orientation> {
    let exif = crate::info::read_exif(path)?;
    let orientation_tag = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?.value.get_uint(0)?;
    image::metadata::Orientation::from_exif(orientation_tag as u8)
}

/// Decodes the camera's preview of the RAW file, the right way up.
pub fn decode(path: &Path, priority: Priority) -> Result<(RgbaImage, Option<ColourProfile>), String> {
    let mut colour_profile = None;
    let image = match read_preview(path)? {
        Preview::Jpeg(jpeg) => {
            let mut decoder = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(jpeg))
                .map_err(|e| e.to_string())?;
            let (w, h) = decoder.dimensions();
            let _reserved_memory = crate::decode::reserve_memory(w, h, decoder.total_bytes(), priority)?;
            let own_orientation = decoder
                .orientation()
                .ok()
                .filter(|orientation| *orientation != image::metadata::Orientation::NoTransforms);
            colour_profile = crate::decode::profile_of(&mut decoder);
            let mut image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
            if let Some(orientation) = own_orientation.or_else(|| raw_orientation(path)) {
                image.apply_orientation(orientation);
            }
            image
        }
        Preview::Rgb { width, height, data } => {
            let _reserved_memory = crate::decode::reserve_memory(width, height, data.len() as u64, priority)?;
            let pixels =
                image::RgbImage::from_raw(width, height, data).ok_or_else(|| t!("decode.broken_preview"))?;
            let mut image = DynamicImage::ImageRgb8(pixels);
            if let Some(orientation) = raw_orientation(path) {
                image.apply_orientation(orientation);
            }
            image
        }
    };
    Ok((image.into_rgba8(), colour_profile))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real RAW files can't be in the repo: set APERTIPH_RAW_SAMPLES to a folder of them (for
    /// example from raw.pixls.us, CC0). Each must give a big preview. One named `*-turned.*`
    /// (orientation 6) must give one that is higher than it is wide.
    #[test]
    fn previews_of_samples() {
        let Ok(folder) = std::env::var("APERTIPH_RAW_SAMPLES") else {
            eprintln!("APERTIPH_RAW_SAMPLES not set: skipped");
            return;
        };
        let mut sample_count = 0;
        for path in
            std::fs::read_dir(folder).unwrap().flatten().map(|entry| entry.path()).filter(|path| is_raw(path))
        {
            let started_at = std::time::Instant::now();
            let (image, _) =
                decode(&path, Priority::Background).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let (w, h) = image.dimensions();
            eprintln!("{}: {w} × {h} in {:?}", path.display(), started_at.elapsed());
            assert!(w.max(h) >= 1000, "{}: a small preview", path.display());
            let facts = read_facts(&path).unwrap();
            eprintln!("  {facts:?}");
            assert!(facts.taken_at.is_some() && !facts.model.is_empty(), "{}: no facts", path.display());
            if path.to_string_lossy().contains("-turned.") {
                assert!(h > w, "{}: not turned", path.display());
            }
            sample_count += 1;
        }
        assert!(sample_count > 0, "no RAW files in APERTIPH_RAW_SAMPLES");
    }
}
