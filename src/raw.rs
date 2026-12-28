//! Camera RAW files, shown by the preview the camera put in them (a JPEG, mostly full size), read
//! through the system's LibRaw (LGPL-2.1 or CDDL-1.0, linked as a shared library). Developing the
//! raw data itself is a raw developer's job (darktable, RawTherapee). No GTK here.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::path::Path;

use image::{DynamicImage, ImageDecoder, RgbaImage};

use crate::colour_profile::ColourProfile;
use crate::decode::Priority;

/// File name endings of camera RAW files.
pub const EXTENSIONS: &[&str] = &[
    "3fr", "arw", "cr2", "cr3", "crw", "dcr", "dng", "erf", "iiq", "kdc", "mef", "mos", "mrw", "nef", "nrw",
    "orf", "pef", "raf", "rw2", "rwl", "sr2", "srf", "srw", "x3f",
];

pub fn is_raw(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// What `libraw_dcraw_make_mem_thumb` gives (libraw_processed_image_t).
#[repr(C)]
struct Processed {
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
    fn libraw_dcraw_make_mem_thumb(data: *mut c_void, errc: *mut c_int) -> *mut Processed;
    fn libraw_dcraw_clear_mem(img: *mut Processed);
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

/// What LibRaw reads about the shot, for RAWs the EXIF reader doesn't know (RAF, CR3…).
#[derive(Debug, Default)]
pub struct Facts {
    /// Unix seconds (LibRaw reads the camera's time as local time).
    pub taken: Option<i64>,
    pub make: String,
    pub model: String,
    pub iso: Option<f32>,
    /// Seconds.
    pub shutter: Option<f32>,
    pub aperture: Option<f32>,
    /// Millimetres.
    pub focal: Option<f32>,
}

fn text(c: &[c_char]) -> String {
    let bytes: Vec<u8> = c.iter().take_while(|&&b| b != 0).map(|&b| b as u8).collect();
    String::from_utf8_lossy(&bytes).trim().to_string()
}

/// The shot's facts, as LibRaw reads them from the file's header (no picture data is read).
pub fn facts(path: &Path) -> Option<Facts> {
    let name = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: as in `preview`; the structs are only read, through LibRaw's own pointers, while
    // the handle is open.
    unsafe {
        let raw = libraw_init(0);
        if raw.is_null() {
            return None;
        }
        let out = (libraw_open_file(raw, name.as_ptr()) == 0).then(|| {
            let ip = &*libraw_get_iparams(raw);
            let o = &*libraw_get_imgother(raw);
            let some = |v: f32| (v > 0.0 && v.is_finite()).then_some(v);
            Facts {
                taken: (o.timestamp > 0).then_some(o.timestamp),
                make: text(&ip.make),
                model: text(&ip.model),
                iso: some(o.iso_speed),
                shutter: some(o.shutter),
                aperture: some(o.aperture),
                focal: some(o.focal_len),
            }
        });
        libraw_close(raw);
        out
    }
}

fn libraw_error(code: c_int) -> String {
    // SAFETY: LibRaw returns a static string for every code.
    unsafe { CStr::from_ptr(libraw_strerror(code)) }.to_string_lossy().into_owned()
}

/// The camera's preview, as LibRaw finds it (the biggest, mostly): JPEG bytes or RGB pixels.
enum Preview {
    Jpeg(Vec<u8>),
    Rgb { width: u32, height: u32, data: Vec<u8> },
}

fn preview(path: &Path) -> Result<Preview, String> {
    let name = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: one handle, used on this thread only and closed on every way out; the processed
    // picture is copied out before LibRaw frees it.
    unsafe {
        let raw = libraw_init(0);
        if raw.is_null() {
            return Err(t!("decode.libraw_start"));
        }
        let result = (|| {
            let e = libraw_open_file(raw, name.as_ptr());
            if e != 0 {
                return Err(libraw_error(e));
            }
            let e = libraw_unpack_thumb(raw);
            if e != 0 {
                return Err(t!("decode.no_preview", error = libraw_error(e)));
            }
            let mut e = 0;
            let img = libraw_dcraw_make_mem_thumb(raw, &mut e);
            if img.is_null() {
                return Err(libraw_error(e));
            }
            let p = &*img;
            let bytes = std::slice::from_raw_parts(p.data.as_ptr(), p.data_size as usize).to_vec();
            let out = match p.kind {
                IMAGE_JPEG => Ok(Preview::Jpeg(bytes)),
                IMAGE_BITMAP if p.colors == 3 && p.bits == 8 => {
                    Ok(Preview::Rgb { width: p.width as u32, height: p.height as u32, data: bytes })
                }
                _ => Err(t!("decode.preview_form")),
            };
            libraw_dcraw_clear_mem(img);
            out
        })();
        libraw_close(raw);
        result
    }
}

/// The orientation the RAW file itself says (TIFF-based RAWs), for a preview without its own.
fn raw_orientation(path: &Path) -> Option<image::metadata::Orientation> {
    let ex = crate::info::exif_of(path)?;
    let v = ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?.value.get_uint(0)?;
    image::metadata::Orientation::from_exif(v as u8)
}

/// The camera's preview of the RAW file, the right way up.
pub fn decode(path: &Path, priority: Priority) -> Result<(RgbaImage, Option<ColourProfile>), String> {
    let mut colours = None;
    let img = match preview(path)? {
        Preview::Jpeg(bytes) => {
            let mut dec = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(bytes))
                .map_err(|e| e.to_string())?;
            let (w, h) = dec.dimensions();
            let _room = crate::decode::room_for(w, h, dec.total_bytes(), priority)?;
            let own = dec.orientation().ok().filter(|o| *o != image::metadata::Orientation::NoTransforms);
            colours = crate::decode::profile_of(&mut dec);
            let mut img = DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
            if let Some(o) = own.or_else(|| raw_orientation(path)) {
                img.apply_orientation(o);
            }
            img
        }
        Preview::Rgb { width, height, data } => {
            let _room = crate::decode::room_for(width, height, data.len() as u64, priority)?;
            let rgb =
                image::RgbImage::from_raw(width, height, data).ok_or_else(|| t!("decode.broken_preview"))?;
            let mut img = DynamicImage::ImageRgb8(rgb);
            if let Some(o) = raw_orientation(path) {
                img.apply_orientation(o);
            }
            img
        }
    };
    Ok((img.into_rgba8(), colours))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real RAW files can't live in the repo: set APERTIPH_RAW_SAMPLES to a folder of them (for
    /// example from raw.pixls.us, CC0). Each must give a big preview; one named `*-turned.*`
    /// (orientation 6) a standing one.
    #[test]
    fn previews_of_samples() {
        let Ok(dir) = std::env::var("APERTIPH_RAW_SAMPLES") else {
            eprintln!("APERTIPH_RAW_SAMPLES not set: skipped");
            return;
        };
        let mut n = 0;
        for f in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| is_raw(p)) {
            let t = std::time::Instant::now();
            let (img, _) =
                decode(&f, Priority::Background).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            let (w, h) = img.dimensions();
            eprintln!("{}: {w} × {h} in {:?}", f.display(), t.elapsed());
            assert!(w.max(h) >= 1000, "{}: a small preview", f.display());
            let facts = facts(&f).unwrap();
            eprintln!("  {facts:?}");
            assert!(facts.taken.is_some() && !facts.model.is_empty(), "{}: no facts", f.display());
            if f.to_string_lossy().contains("-turned.") {
                assert!(h > w, "{}: not turned", f.display());
            }
            n += 1;
        }
        assert!(n > 0, "no RAW files in APERTIPH_RAW_SAMPLES");
    }
}
