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

pub use tiph::testing::run_with_file_size_limit;

/// A fresh folder for a test, removed again when dropped. Most tests make it first, so it also tells the
/// package `tiph` which program this is, as `main` does.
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

/// The image turned clockwise by `quarter_turns`.
pub fn turned_image(image: &RgbaImage, quarter_turns: u32) -> RgbaImage {
    match quarter_turns % 4 {
        1 => imageops::rotate90(image),
        2 => imageops::rotate180(image),
        3 => imageops::rotate270(image),
        _ => image.clone(),
    }
}

/// If a test finds more states than this, what it explores should be made simpler.
const MAX_STATES: usize = 20_000;

/// Tries every event in every state that it finds, the shortest sequences first, until it finds no new
/// state. It returns every state that can be reached, each with the first sequence of events that led
/// there. `run_events` starts from the beginning, carries out the events, checks what must always be
/// true, and returns the state.
pub fn explore_states<Event: Copy, State: Ord + Clone>(
    events: &[Event],
    run_events: impl Fn(&[Event]) -> State,
) -> BTreeMap<State, Vec<Event>> {
    let exploration =
        std::pin::pin!(explore_states_async(events, async |event_sequence: &[Event]| run_events(
            event_sequence
        )));
    match exploration.poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(sequences_by_state) => sequences_by_state,
        std::task::Poll::Pending => unreachable!("nothing in it waits"),
    }
}

/// The same, for a `run_events` that has to wait for what it does.
pub async fn explore_states_async<Event: Copy, State: Ord + Clone>(
    events: &[Event],
    run_events: impl AsyncFn(&[Event]) -> State,
) -> BTreeMap<State, Vec<Event>> {
    let mut sequences_by_state = BTreeMap::from([(run_events(&[]).await, Vec::new())]);
    let mut untried_sequences: Vec<Vec<Event>> = vec![Vec::new()];
    while !untried_sequences.is_empty() {
        for event_sequence in std::mem::take(&mut untried_sequences) {
            for event in events {
                let longer_sequence = [event_sequence.as_slice(), &[*event]].concat();
                if let Entry::Vacant(entry) = sequences_by_state.entry(run_events(&longer_sequence).await) {
                    entry.insert(longer_sequence.clone());
                    untried_sequences.push(longer_sequence);
                }
            }
        }
        assert!(sequences_by_state.len() < MAX_STATES, "more than {MAX_STATES} states");
    }
    sequences_by_state
}

pub fn display_p3_profile() -> Vec<u8> {
    ColorProfile::new_display_p3().encode().unwrap()
}

/// sRGB's red, (255, 0, 0), as numbers in Display P3. (Display P3's own red is outside sRGB.)
pub const SRGB_RED_IN_P3: [u8; 4] = [234, 51, 35, 255];

pub fn are_colours_near(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= tolerance)
}

/// Makes pictures of sRGB's red, written in Display P3 with a profile that says so: a JPEG, a PNG, a
/// WebP, and a HEIC where there is an encoder for it.
pub fn make_wide_colour_pictures(folder: &Path) -> Vec<PathBuf> {
    let red_image = RgbaImage::from_pixel(32, 24, Rgba(SRGB_RED_IN_P3));
    let opaque_image = DynamicImage::ImageRgba8(red_image.clone()).into_rgb8();
    let paths: Vec<PathBuf> =
        ["a.jpg", "a.png", "a.webp", "a.heic"].iter().map(|name| folder.join(name)).collect();
    let create_file = |index: usize| std::fs::File::create(&paths[index]).unwrap();
    let mut jpeg_encoder = JpegEncoder::new_with_quality(create_file(0), 95);
    jpeg_encoder.set_icc_profile(display_p3_profile()).unwrap();
    opaque_image.write_with_encoder(jpeg_encoder).unwrap();
    let mut png_encoder = PngEncoder::new(create_file(1));
    png_encoder.set_icc_profile(display_p3_profile()).unwrap();
    red_image.write_with_encoder(png_encoder).unwrap();
    let mut webp_encoder = WebPEncoder::new_lossless(create_file(2));
    webp_encoder.set_icc_profile(display_p3_profile()).unwrap();
    red_image.write_with_encoder(webp_encoder).unwrap();
    let heif_written = write_heif(&red_image, &paths[3], false, Some(display_p3_profile()));
    if heif_written.is_none() {
        eprintln!("no HEIC encoder here: skipped");
        return paths[..3].to_vec();
    }
    paths
}

/// Writes `image` as HEIC (x265) or AVIF (aom), with an ICC profile if there is one. None: libheif has
/// no such encoder here.
pub fn write_heif(image: &RgbaImage, path: &Path, is_avif: bool, icc_profile: Option<Vec<u8>>) -> Option<()> {
    let libheif = LibHeif::new();
    let compression = if is_avif { CompressionFormat::Av1 } else { CompressionFormat::Hevc };
    let mut encoder = libheif.encoder_for_format(compression).ok()?;
    encoder.set_quality(EncoderQuality::Lossy(95)).ok()?;
    let (w, h) = image.dimensions();
    let mut heif_image = Image::new(w, h, ColorSpace::Rgb(RgbChroma::Rgb)).ok()?;
    heif_image.create_plane(Channel::Interleaved, w, h, 8).ok()?;
    if let Some(icc_profile) = icc_profile {
        heif_image
            .set_color_profile_raw(&ColorProfileRaw::new(color_profile_types::PROF, icc_profile))
            .ok()?;
    }
    {
        let mut planes = heif_image.planes_mut();
        let plane = planes.interleaved.as_mut()?;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let pixel = image.get_pixel(x as u32, y as u32);
                plane.data[y * plane.stride + x * 3..y * plane.stride + x * 3 + 3]
                    .copy_from_slice(&pixel.0[..3]);
            }
        }
    }
    let mut context = HeifContext::new().ok()?;
    context.encode_image(&heif_image, &mut encoder, None).ok()?;
    context.write_to_file(path.to_str()?).ok()
}
