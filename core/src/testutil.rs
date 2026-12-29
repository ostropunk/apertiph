//! Helpers for the tests, here and in the window.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::path::{Path, PathBuf};

use image::codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder};
use image::{DynamicImage, ImageEncoder, Rgba, RgbaImage, imageops};
use libheif_rs::{
    Channel, ColorProfileRaw, ColorSpace, CompressionFormat, EncoderQuality, HeifContext, Image, LibHeif,
    RgbChroma, color_profile_types,
};
use moxcms::ColorProfile;

pub use tiph::testing::with_room_for;

/// A fresh folder for a test, removed again when dropped. The first thing most tests make: so it also says which
/// program this is, as `main` does.
pub struct TempDir(tiph::testing::TempDir);

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        crate::start();
        TempDir(tiph::testing::TempDir::new(name))
    }

    /// One on another disk; None where there is none.
    pub fn on_another_disk(name: &str) -> Option<TempDir> {
        crate::start();
        tiph::testing::TempDir::on_another_disk(name).map(TempDir)
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

/// The picture turned by `quarters` quarter turns clockwise.
pub fn turned(img: &RgbaImage, quarters: u32) -> RgbaImage {
    match quarters % 4 {
        1 => imageops::rotate90(img),
        2 => imageops::rotate180(img),
        3 => imageops::rotate270(img),
        _ => img.clone(),
    }
}

/// More than this is a machine that needs a smaller model.
const MAX_STATES: usize = 20_000;

/// Tries every event in every state that is found, the shortest ways first, until nothing new is found:
/// what it gives is all that can be reached, each state with the first way to it. `run` starts from the
/// beginning, does these events, checks what must always hold, and gives the state.
pub fn explore<Event: Copy, State: Ord + Clone>(
    events: &[Event],
    run: impl Fn(&[Event]) -> State,
) -> BTreeMap<State, Vec<Event>> {
    let exploring = std::pin::pin!(explore_slowly(events, async |way: &[Event]| run(way)));
    match exploring.poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(ways) => ways,
        std::task::Poll::Pending => unreachable!("nothing in it waits"),
    }
}

/// The same where `run` has to wait for what it does.
pub async fn explore_slowly<Event: Copy, State: Ord + Clone>(
    events: &[Event],
    run: impl AsyncFn(&[Event]) -> State,
) -> BTreeMap<State, Vec<Event>> {
    let mut ways = BTreeMap::from([(run(&[]).await, Vec::new())]);
    let mut untried: Vec<Vec<Event>> = vec![Vec::new()];
    while !untried.is_empty() {
        for way in std::mem::take(&mut untried) {
            for event in events {
                let longer_way = [way.as_slice(), &[*event]].concat();
                if let Entry::Vacant(entry) = ways.entry(run(&longer_way).await) {
                    entry.insert(longer_way.clone());
                    untried.push(longer_way);
                }
            }
        }
        assert!(ways.len() < MAX_STATES, "more than {MAX_STATES} states");
    }
    ways
}

pub fn display_p3() -> Vec<u8> {
    ColorProfile::new_display_p3().encode().unwrap()
}

/// (1, 0, 0) of Display P3 lies outside sRGB; this is sRGB's own red, written in it.
pub const SRGB_RED_IN_P3: [u8; 4] = [234, 51, 35, 255];

pub fn is_near(a: [u8; 4], b: [u8; 4], by: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= by)
}

/// Pictures of sRGB's red, written in Display P3 with a profile that says so: one of each kind of
/// file that can be made here.
pub fn wide_pictures(folder: &Path) -> Vec<PathBuf> {
    let red = RgbaImage::from_pixel(32, 24, Rgba(SRGB_RED_IN_P3));
    let opaque = DynamicImage::ImageRgba8(red.clone()).into_rgb8();
    let files: Vec<PathBuf> =
        ["a.jpg", "a.png", "a.webp", "a.heic"].iter().map(|name| folder.join(name)).collect();
    let file = |i: usize| std::fs::File::create(&files[i]).unwrap();
    let mut jpeg = JpegEncoder::new_with_quality(file(0), 95);
    jpeg.set_icc_profile(display_p3()).unwrap();
    opaque.write_with_encoder(jpeg).unwrap();
    let mut png = PngEncoder::new(file(1));
    png.set_icc_profile(display_p3()).unwrap();
    red.write_with_encoder(png).unwrap();
    let mut webp = WebPEncoder::new_lossless(file(2));
    webp.set_icc_profile(display_p3()).unwrap();
    red.write_with_encoder(webp).unwrap();
    let written = write_heif(&red, &files[3], false, Some(display_p3()));
    if written.is_none() {
        eprintln!("no HEIC encoder here: skipped");
        return files[..3].to_vec();
    }
    files
}

/// Writes `img` as HEIC (x265) or AVIF (aom), with an ICC profile if there is one; None where libheif
/// has no such encoder.
pub fn write_heif(img: &RgbaImage, path: &Path, avif: bool, icc: Option<Vec<u8>>) -> Option<()> {
    let lib = LibHeif::new();
    let format = if avif { CompressionFormat::Av1 } else { CompressionFormat::Hevc };
    let mut enc = lib.encoder_for_format(format).ok()?;
    enc.set_quality(EncoderQuality::Lossy(95)).ok()?;
    let (w, h) = img.dimensions();
    let mut out = Image::new(w, h, ColorSpace::Rgb(RgbChroma::Rgb)).ok()?;
    out.create_plane(Channel::Interleaved, w, h, 8).ok()?;
    if let Some(icc) = icc {
        out.set_color_profile_raw(&ColorProfileRaw::new(color_profile_types::PROF, icc)).ok()?;
    }
    {
        let mut planes = out.planes_mut();
        let p = planes.interleaved.as_mut()?;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let px = img.get_pixel(x as u32, y as u32);
                p.data[y * p.stride + x * 3..y * p.stride + x * 3 + 3].copy_from_slice(&px.0[..3]);
            }
        }
    }
    let mut ctx = HeifContext::new().ok()?;
    ctx.encode_image(&out, &mut enc, None).ok()?;
    ctx.write_to_file(path.to_str()?).ok()
}
