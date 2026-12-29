//! Turns picture files for good, so that every app shows them turned. No picture quality is lost:
//! - JPEG: libjpeg-turbo's lossless transform moves the picture's blocks; it doesn't decode and
//!   save them again. Then the EXIF orientation is set to "normal". If the size isn't a whole number
//!   of blocks, a strip of a few pixels at the edge is lost (`TurnMethod::Trimmed`).
//! - PNG, lossless WebP, BMP: the pixels are saved turned, which these formats do without loss.
//!   Every other chunk (text, colour profile, EXIF) is kept.
//! - Lossy WebP and TIFF: only their orientation tag changes. (Saving lossy WebP again would cost
//!   quality; TIFF keeps its metadata in the file's own structure.) Some apps ignore the tag.
//!
//! The picture is turned from the way Apertiph shows it: a camera's orientation tag counts.
//! No GTK here.

use std::fs;
use std::io::Cursor;
use std::ops::Range;
use std::path::Path;

use image::{DynamicImage, ImageFormat};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}", t!("turn.unsupported", format = .0))]
    Unsupported(String),
    #[error("{}", t!("turn.animated"))]
    Animated,
    #[error("{}", t!("turn.extra"))]
    HasExtraContent,
    #[error("{}", t!("turn.no_tag"))]
    NoOrientationTag,
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    BadPicture(String),
}

fn bad_picture_error(e: impl std::fmt::Display) -> Error {
    Error::BadPicture(e.to_string())
}

/// How a file was turned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TurnMethod {
    /// Its pixels, without any loss.
    Pixels,
    /// Its pixels, without loss, except for a strip of a few pixels: a JPEG whose size isn't a whole
    /// number of blocks loses this many pixels at the left and top edge, as it shows after the turn.
    Trimmed { left: u32, top: u32 },
    /// Only its orientation tag.
    OrientationTag,
}

/// Whether Apertiph can turn the file. It looks at the file's name, else at its first bytes;
/// `turn_file` checks the whole file.
pub fn can_turn(path: &Path) -> bool {
    let format = ImageFormat::from_path(path).ok().or_else(|| crate::folder::format_by_content(path));
    matches!(
        format,
        Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Bmp | ImageFormat::Tiff)
    )
}

/// Turns the picture at `path` clockwise by `quarter_turns` (3: one to the left).
pub fn turn_file(path: &Path, quarter_turns: u32) -> Result<TurnMethod, Error> {
    let _change_lock = crate::fsx::lock_file_changes();
    let path = fs::canonicalize(path)?; // a link: turn the picture it points to, keep the link
    if crate::heif::format_name(&path).is_some() || crate::raw::is_raw(&path) {
        return Err(Error::Unsupported(
            crate::decode::format_name_of_file(&path).map(str::to_string).unwrap_or_else(|| t!("turn.these")),
        ));
    }
    let metadata_before = fs::metadata(&path)?;
    let data = fs::read(&path)?;
    let format = image::guess_format(&data).map_err(bad_picture_error)?;
    // (Of a TIFF only the tag is changed, without decoding: any size will do.)
    let _reserved_memory = match format {
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Bmp => {
            Some(crate::decode::reserve_memory_to_turn(&path).map_err(Error::BadPicture)?)
        }
        _ => None,
    };
    let (turned_data, method) = match format {
        ImageFormat::Jpeg => turn_jpeg(&data, quarter_turns)?,
        ImageFormat::Png => turn_png(&data, quarter_turns)?,
        ImageFormat::WebP => turn_webp(&data, quarter_turns)?,
        ImageFormat::Bmp => turn_bmp(&data, quarter_turns)?,
        ImageFormat::Tiff => turn_tiff(&data, quarter_turns)?,
        other_format => return Err(Error::Unsupported(crate::decode::format_name(other_format).to_string())),
    };
    if let Some(mut turned_data) = turned_data {
        turned_data.extend(data_after_picture(format, &data));
        crate::fsx::write_if_unchanged(&path, &turned_data, &metadata_before)?;
    }
    Ok(method)
}

/// What some programs add after the end of the picture in its file. It is kept, though Apertiph
/// can't know what it is.
fn data_after_picture(format: ImageFormat, data: &[u8]) -> &[u8] {
    let picture_end = match format {
        ImageFormat::Jpeg => jpeg_end(data),
        ImageFormat::Png => png_chunks(data)
            .ok()
            .map(|chunks| 8 + chunks.iter().map(|chunk| chunk.all_bytes.len()).sum::<usize>()),
        ImageFormat::WebP => {
            u32_at(data, 4, false).map(|riff_len| 8 + (riff_len as usize).next_multiple_of(2))
        }
        _ => None, // BMP and TIFF: all of the file is kept as it is
    };
    picture_end.and_then(|picture_end| data.get(picture_end..)).unwrap_or_default()
}

// --- turns and mirrors ---------------------------------------------------------------------

/// How a picture is shown: mirrored (left to right) if `is_mirrored`, then turned clockwise by
/// `quarter_turns`. These eight combinations are the eight EXIF orientations.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Orientation {
    quarter_turns: u8,
    is_mirrored: bool,
}

impl Orientation {
    const UPRIGHT: Orientation = Orientation { quarter_turns: 0, is_mirrored: false };

    /// How a picture with this EXIF orientation is made from its stored pixels.
    fn from_exif(orientation_tag: u16) -> Orientation {
        let (quarter_turns, is_mirrored) = match orientation_tag {
            2 => (0, true),
            3 => (2, false),
            4 => (2, true),
            5 => (3, true),
            6 => (1, false),
            7 => (1, true),
            8 => (3, false),
            _ => (0, false),
        };
        Orientation { quarter_turns, is_mirrored }
    }

    fn to_exif(self) -> u16 {
        match (self.quarter_turns, self.is_mirrored) {
            (0, false) => 1,
            (0, true) => 2,
            (2, false) => 3,
            (2, true) => 4,
            (3, true) => 5,
            (1, false) => 6,
            (1, true) => 7,
            _ => 8,
        }
    }

    /// This orientation, then turned clockwise by `quarter_turns` more.
    fn then_turn(self, quarter_turns: u32) -> Orientation {
        Orientation { quarter_turns: ((self.quarter_turns as u32 + quarter_turns) % 4) as u8, ..self }
    }

    fn swaps_sides(self) -> bool {
        self.quarter_turns % 2 == 1
    }

    fn apply(self, image: DynamicImage) -> DynamicImage {
        let image = if self.is_mirrored { image.fliph() } else { image };
        match self.quarter_turns {
            1 => image.rotate90(),
            2 => image.rotate180(),
            3 => image.rotate270(),
            _ => image,
        }
    }

    /// Where pixel (x, y) of a w × h picture goes in the turned picture.
    fn new_position(self, x: usize, y: usize, w: usize, h: usize) -> (usize, usize) {
        let x = if self.is_mirrored { w - 1 - x } else { x };
        match self.quarter_turns {
            1 => (h - 1 - y, x),
            2 => (w - 1 - x, h - 1 - y),
            3 => (y, w - 1 - x),
            _ => (x, y),
        }
    }

    fn new_size(self, w: usize, h: usize) -> (usize, usize) {
        if self.swaps_sides() { (h, w) } else { (w, h) }
    }
}

/// Turns pixels of `bytes_per_pixel` bytes each. The rows have no padding.
fn turn_pixels(
    pixels: &[u8],
    w: usize,
    h: usize,
    bytes_per_pixel: usize,
    orientation: Orientation,
) -> Vec<u8> {
    let (new_w, _) = orientation.new_size(w, h);
    let mut new_pixels = vec![0; pixels.len()];
    for y in 0..h {
        for x in 0..w {
            let (new_x, new_y) = orientation.new_position(x, y, w, h);
            let (from, to) = ((y * w + x) * bytes_per_pixel, (new_y * new_w + new_x) * bytes_per_pixel);
            new_pixels[to..to + bytes_per_pixel].copy_from_slice(&pixels[from..from + bytes_per_pixel]);
        }
    }
    new_pixels
}

/// Turns rows of `stride` bytes, with `bits_per_pixel` bits a pixel. The new rows have `new_stride`
/// bytes. If a pixel is smaller than a byte, the first one is in the highest bits, as in PNG and BMP.
fn turn_rows(
    rows: &[u8],
    stride: usize,
    (w, h): (usize, usize),
    bits_per_pixel: usize,
    orientation: Orientation,
    new_stride: usize,
) -> Vec<u8> {
    let (new_w, new_h) = orientation.new_size(w, h);
    let rows = rows.chunks(stride).take(h);
    let mut new_rows = vec![0; new_stride * new_h];
    if bits_per_pixel >= 8 {
        let unpadded: Vec<u8> = rows.flat_map(|row| &row[..w * bits_per_pixel / 8]).copied().collect();
        let turned_pixels = turn_pixels(&unpadded, w, h, bits_per_pixel / 8, orientation);
        for (new_row, turned_row) in
            new_rows.chunks_mut(new_stride).zip(turned_pixels.chunks(new_w * bits_per_pixel / 8))
        {
            new_row[..turned_row.len()].copy_from_slice(turned_row);
        }
        return new_rows;
    }
    // While turning, each pixel has a byte of its own; afterwards they are packed again.
    let bit_position = |x: usize| (x * bits_per_pixel / 8, 8 - bits_per_pixel - (x * bits_per_pixel % 8));
    let mut one_byte_pixels = Vec::with_capacity(w * h);
    for row in rows {
        one_byte_pixels.extend(
            (0..w)
                .map(bit_position)
                .map(|(byte, shift)| (row[byte] >> shift) & ((1 << bits_per_pixel) - 1) as u8),
        );
    }
    let turned_pixels = turn_pixels(&one_byte_pixels, w, h, 1, orientation);
    for (new_row, turned_row) in new_rows.chunks_mut(new_stride).zip(turned_pixels.chunks(new_w)) {
        for (x, pixel) in turned_row.iter().enumerate() {
            let (byte, shift) = bit_position(x);
            new_row[byte] |= pixel << shift;
        }
    }
    new_rows
}

// --- EXIF and XMP --------------------------------------------------------------------------

/// One image file directory (IFD) of TIFF-structured data (an EXIF block, or a TIFF file): where its
/// orientation value is, and where its link to the next IFD is (in EXIF, the thumbnail's).
struct TiffIfd {
    is_big_endian: bool,
    orientation_offset: Option<usize>,
    next_link_offset: usize,
}

fn u16_at(data: &[u8], offset: usize, is_big_endian: bool) -> Option<u16> {
    let bytes: [u8; 2] = data.get(offset..offset + 2)?.try_into().ok()?;
    Some(if is_big_endian { u16::from_be_bytes(bytes) } else { u16::from_le_bytes(bytes) })
}

fn u32_at(data: &[u8], offset: usize, is_big_endian: bool) -> Option<u32> {
    let bytes: [u8; 4] = data.get(offset..offset + 4)?.try_into().ok()?;
    Some(if is_big_endian { u32::from_be_bytes(bytes) } else { u32::from_le_bytes(bytes) })
}

fn first_ifd(data: &[u8]) -> Option<TiffIfd> {
    let is_big_endian = match data.get(0..4)? {
        b"II*\0" => false,
        b"MM\0*" => true,
        _ => return None,
    };
    ifd_at(data, u32_at(data, 4, is_big_endian)? as usize, is_big_endian)
}

fn ifd_at(data: &[u8], ifd_offset: usize, is_big_endian: bool) -> Option<TiffIfd> {
    let entry_count = u16_at(data, ifd_offset, is_big_endian)? as usize;
    let mut orientation_offset = None;
    for i in 0..entry_count {
        let entry_offset = ifd_offset + 2 + 12 * i;
        // Orientation: tag 0x0112, type 3 (SHORT). There is one value, stored in the entry itself.
        if u16_at(data, entry_offset, is_big_endian)? == 0x0112
            && u16_at(data, entry_offset + 2, is_big_endian)? == 3
        {
            orientation_offset = Some(entry_offset + 8);
        }
    }
    let next_link_offset = ifd_offset + 2 + 12 * entry_count;
    data.get(next_link_offset..next_link_offset + 4)?;
    Some(TiffIfd { is_big_endian, orientation_offset, next_link_offset })
}

fn read_orientation_tag(tiff: &[u8]) -> Option<u16> {
    let ifd = first_ifd(tiff)?;
    u16_at(tiff, ifd.orientation_offset?, ifd.is_big_endian).filter(|tag| (1..=8).contains(tag))
}

/// Sets the orientation in place; false if there is none to set.
fn set_orientation_tag(tiff: &mut [u8], orientation_tag: u16) -> bool {
    let Some(ifd) = first_ifd(tiff) else { return false };
    let Some(offset) = ifd.orientation_offset else { return false };
    let bytes = if ifd.is_big_endian { orientation_tag.to_be_bytes() } else { orientation_tag.to_le_bytes() };
    tiff[offset..offset + 2].copy_from_slice(&bytes);
    true
}

/// Removes the link to the EXIF thumbnail. The thumbnail isn't turned, and some file managers
/// would show it.
fn unlink_exif_thumbnail(tiff: &mut [u8]) {
    if let Some(ifd) = first_ifd(tiff) {
        tiff[ifd.next_link_offset..ifd.next_link_offset + 4].fill(0);
    }
}

/// EXIF data holding only an orientation (little-endian TIFF, one entry).
fn exif_with_orientation(orientation_tag: u16) -> Vec<u8> {
    let mut exif = b"II*\0".to_vec();
    exif.extend(8u32.to_le_bytes());
    exif.extend(1u16.to_le_bytes());
    exif.extend(0x0112u16.to_le_bytes());
    exif.extend(3u16.to_le_bytes());
    exif.extend(1u32.to_le_bytes());
    exif.extend(orientation_tag.to_le_bytes());
    exif.extend([0, 0]);
    exif.extend(0u32.to_le_bytes());
    exif
}

/// Sets every `tiff:Orientation` in XMP (darktable, Lightroom and others write one) to
/// `orientation_tag`. One digit replaces one digit, so the length stays the same.
fn set_xmp_orientation(xmp: &mut [u8], orientation_tag: u16) {
    const NAME: &[u8] = b"tiff:Orientation";
    let mut search_start = 0;
    while let Some(name_start) = xmp[search_start..]
        .windows(NAME.len())
        .position(|window| window == NAME)
        .map(|position| position + search_start)
    {
        let mut value_offset = name_start + NAME.len();
        while value_offset < xmp.len()
            && matches!(xmp[value_offset], b'=' | b'"' | b'\'' | b'>' | b' ' | b'\t' | b'\r' | b'\n')
        {
            value_offset += 1;
        }
        let is_single_digit = xmp.get(value_offset).is_some_and(|byte| (b'1'..=b'8').contains(byte))
            && !xmp.get(value_offset + 1).is_some_and(u8::is_ascii_digit);
        if is_single_digit {
            xmp[value_offset] = b'0' + orientation_tag as u8;
        }
        search_start = value_offset.max(name_start + 1);
    }
}

const JPEG_XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

// --- JPEG ----------------------------------------------------------------------------------

/// The marker segments before the picture data: (marker, payload).
fn jpeg_segments(data: &[u8]) -> Vec<(u8, Range<usize>)> {
    let mut segments = vec![];
    let mut offset = 2;
    while offset + 4 <= data.len() && data[offset] == 0xFF {
        let marker = data[offset + 1];
        if marker == 0xFF {
            offset += 1; // fill byte
            continue;
        }
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([data[offset + 2], data[offset + 3]]) as usize;
        if len < 2 || offset + 2 + len > data.len() {
            break;
        }
        segments.push((marker, offset + 4..offset + 2 + len));
        offset += 2 + len;
    }
    segments
}

/// Where the JPEG's first picture ends (after its EOI marker).
fn jpeg_end(data: &[u8]) -> Option<usize> {
    let mut offset = 2;
    loop {
        // A marker segment.
        while *data.get(offset)? == 0xFF && *data.get(offset + 1)? == 0xFF {
            offset += 1;
        }
        if *data.get(offset)? != 0xFF {
            return None;
        }
        let marker = *data.get(offset + 1)?;
        if marker == 0xD9 {
            return Some(offset + 2);
        }
        let len = u16::from_be_bytes([*data.get(offset + 2)?, *data.get(offset + 3)?]) as usize;
        offset += 2 + len;
        if marker != 0xDA {
            continue;
        }
        // Picture data, up to the next marker that isn't a stuffed byte or a restart.
        loop {
            let marker_start = data.get(offset..)?.iter().position(|&byte| byte == 0xFF)? + offset;
            match *data.get(marker_start + 1)? {
                0x00 | 0xD0..=0xD7 | 0xFF => offset = marker_start + 1,
                _ => {
                    offset = marker_start;
                    break;
                }
            }
        }
    }
}

fn turn_jpeg(data: &[u8], quarter_turns: u32) -> Result<(Option<Vec<u8>>, TurnMethod), Error> {
    let segments = jpeg_segments(data);
    let is_exif = |(marker, range): &(u8, Range<usize>)| {
        *marker == 0xE1 && data[range.clone()].starts_with(b"Exif\0\0")
    };
    // A second picture (MPF: depth maps, previews), or a video after the first (motion photos).
    let has_mpf =
        segments.iter().any(|(marker, range)| *marker == 0xE2 && data[range.clone()].starts_with(b"MPF\0"));
    let bytes_after_end = jpeg_end(data).map_or(&[][..], |end| &data[end..]);
    let has_second_picture_or_video = bytes_after_end.windows(3).any(|window| window == [0xFF, 0xD8, 0xFF])
        || bytes_after_end.windows(4).any(|window| window == b"ftyp");
    if has_mpf || has_second_picture_or_video {
        return Err(Error::HasExtraContent);
    }
    let orientation_tag = segments
        .iter()
        .find(|segment| is_exif(segment))
        .and_then(|(_, range)| read_orientation_tag(&data[range.start + 6..range.end]));
    let orientation = Orientation::from_exif(orientation_tag.unwrap_or(1)).then_turn(quarter_turns);
    if orientation == Orientation::UPRIGHT && orientation_tag.is_none_or(|tag| tag == 1) {
        return Ok((None, TurnMethod::Pixels));
    }
    use turbojpeg::TransformOp as Op;
    let transform_op = match (orientation.quarter_turns, orientation.is_mirrored) {
        (0, false) => Op::None,
        (1, false) => Op::Rot90,
        (2, false) => Op::Rot180,
        (3, false) => Op::Rot270,
        (0, true) => Op::Hflip,
        (1, true) => Op::Transverse,
        (2, true) => Op::Vflip,
        _ => Op::Transpose,
    };
    // Perfect if the size allows it; else the strip of partial blocks at the edge is cut off.
    let mut transform = turbojpeg::Transform::op(transform_op);
    transform.perfect = true;
    transform.optimize = true; // the file doesn't grow
    let (mut turned_data, method) = match turbojpeg::transform(&transform, data) {
        Ok(turned) => (turned.to_vec(), TurnMethod::Pixels),
        Err(_) => {
            transform.perfect = false;
            transform.trim = true;
            let turned_data = turbojpeg::transform(&transform, data).map_err(bad_picture_error)?.to_vec();
            // The partial blocks are at the right and bottom edges of the stored picture. If the
            // transform mirrors that side they would come first, which JPEG can't do: they are cut off.
            let picture_size = |jpeg: &[u8]| {
                turbojpeg::read_header(jpeg)
                    .map(|header| (header.width, header.height))
                    .map_err(bad_picture_error)
            };
            let ((w, h), (new_w, new_h)) = (picture_size(data)?, picture_size(&turned_data)?);
            let (full_w, full_h) = orientation.new_size(w, h);
            (turned_data, TurnMethod::Trimmed { left: (full_w - new_w) as u32, top: (full_h - new_h) as u32 })
        }
    };
    for (marker, range) in jpeg_segments(&turned_data) {
        let segment = &mut turned_data[range];
        if marker == 0xE1 && segment.starts_with(b"Exif\0\0") {
            set_orientation_tag(&mut segment[6..], 1);
            unlink_exif_thumbnail(&mut segment[6..]);
        } else if marker == 0xE1 && segment.starts_with(JPEG_XMP_HEADER) {
            set_xmp_orientation(segment, 1);
        }
    }
    Ok((Some(turned_data), method))
}

// --- PNG -----------------------------------------------------------------------------------

struct PngChunk<'a> {
    kind: [u8; 4],
    data: &'a [u8],
    /// The whole chunk: length, kind, data, CRC.
    all_bytes: &'a [u8],
}

fn png_chunks(data: &[u8]) -> Result<Vec<PngChunk<'_>>, Error> {
    let damaged_error = || Error::BadPicture(t!("turn.damaged", format = "PNG"));
    if data.get(0..8) != Some(b"\x89PNG\r\n\x1a\n") {
        return Err(damaged_error());
    }
    let mut chunks = vec![];
    let mut offset = 8;
    while offset < data.len() {
        let len = u32_at(data, offset, true).ok_or_else(damaged_error)? as usize;
        let end = offset.checked_add(12 + len).filter(|&end| end <= data.len()).ok_or_else(damaged_error)?;
        let kind: [u8; 4] = data[offset + 4..offset + 8].try_into().unwrap();
        chunks.push(PngChunk {
            kind,
            data: &data[offset + 8..offset + 8 + len],
            all_bytes: &data[offset..end],
        });
        offset = end;
        if &kind == b"IEND" {
            break;
        }
    }
    Ok(chunks)
}

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = !0u32;
    for part in parts {
        for &byte in *part {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
            }
        }
    }
    !crc
}

fn append_png_chunk(png_data: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
    png_data.extend((data.len() as u32).to_be_bytes());
    png_data.extend(kind);
    png_data.extend(data);
    png_data.extend(crc32(&[kind, data]).to_be_bytes());
}

fn turn_png(data: &[u8], quarter_turns: u32) -> Result<(Option<Vec<u8>>, TurnMethod), Error> {
    let chunks = png_chunks(data)?;
    if chunks.iter().any(|chunk| &chunk.kind == b"acTL") {
        return Err(Error::Animated);
    }
    let orientation_tag =
        chunks.iter().find(|chunk| &chunk.kind == b"eXIf").and_then(|chunk| read_orientation_tag(chunk.data));
    let orientation = Orientation::from_exif(orientation_tag.unwrap_or(1)).then_turn(quarter_turns);
    if orientation == Orientation::UPRIGHT && orientation_tag.is_none_or(|tag| tag == 1) {
        return Ok((None, TurnMethod::Pixels));
    }

    // The samples as stored (palette indices stay indices, 16 bits stay 16 bits).
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info().map_err(bad_picture_error)?;
    let mut pixels =
        vec![0; reader.output_buffer_size().ok_or_else(|| bad_picture_error(t!("turn.too_big")))?];
    let frame = reader.next_frame(&mut pixels).map_err(bad_picture_error)?;
    let (w, h) = (frame.width as usize, frame.height as usize);
    let (color_type, bit_depth) = (frame.color_type, frame.bit_depth);
    let bits_per_pixel = color_type.samples() * bit_depth as usize;
    let palette = reader.info().palette.as_ref().map(|palette| palette.to_vec());
    let (new_w, new_h) = orientation.new_size(w, h);
    let turned_pixels = turn_rows(
        &pixels,
        frame.line_size,
        (w, h),
        bits_per_pixel,
        orientation,
        (new_w * bits_per_pixel).div_ceil(8),
    );

    // The png crate makes the new picture data; every other chunk is the file's own.
    let mut encoded = vec![];
    {
        let mut encoder = png::Encoder::new(&mut encoded, new_w as u32, new_h as u32);
        encoder.set_color(color_type);
        encoder.set_depth(bit_depth);
        if let Some(palette) = palette {
            encoder.set_palette(palette);
        }
        let mut writer = encoder.write_header().map_err(bad_picture_error)?;
        writer.write_image_data(&turned_pixels).map_err(bad_picture_error)?;
        writer.finish().map_err(bad_picture_error)?;
    }
    let encoded_chunks = png_chunks(&encoded)?;
    let mut turned_data = data[..8].to_vec();
    let mut has_written_pixels = false;
    for chunk in &chunks {
        match &chunk.kind {
            b"IHDR" => {
                let mut header = chunk.data.to_vec();
                header[0..4].copy_from_slice(&(new_w as u32).to_be_bytes());
                header[4..8].copy_from_slice(&(new_h as u32).to_be_bytes());
                header[12] = 0; // not interlaced any more
                append_png_chunk(&mut turned_data, b"IHDR", &header);
            }
            b"IDAT" if !has_written_pixels => {
                has_written_pixels = true;
                for pixel_chunk in encoded_chunks.iter().filter(|pixel_chunk| &pixel_chunk.kind == b"IDAT") {
                    turned_data.extend(pixel_chunk.all_bytes);
                }
            }
            b"IDAT" => {}
            b"eXIf" => {
                let mut exif = chunk.data.to_vec();
                set_orientation_tag(&mut exif, 1);
                unlink_exif_thumbnail(&mut exif);
                append_png_chunk(&mut turned_data, b"eXIf", &exif);
            }
            b"pHYs" if orientation.swaps_sides() && chunk.data.len() == 9 => {
                // Pixels per unit across and down change places too.
                let mut density = chunk.data.to_vec();
                density[0..4].copy_from_slice(&chunk.data[4..8]);
                density[4..8].copy_from_slice(&chunk.data[0..4]);
                append_png_chunk(&mut turned_data, b"pHYs", &density);
            }
            // Uncompressed XMP.
            b"iTXt" if chunk.data.starts_with(b"XML:com.adobe.xmp\0\0") => {
                let mut xmp = chunk.data.to_vec();
                set_xmp_orientation(&mut xmp, 1);
                append_png_chunk(&mut turned_data, b"iTXt", &xmp);
            }
            _ => turned_data.extend(chunk.all_bytes),
        }
    }
    Ok((Some(turned_data), TurnMethod::Pixels))
}

// --- WebP ----------------------------------------------------------------------------------

/// A RIFF chunk: its kind and data.
type RiffChunk<'a> = ([u8; 4], &'a [u8]);

fn riff_chunks(data: &[u8]) -> Result<Vec<RiffChunk<'_>>, Error> {
    let damaged_error = || Error::BadPicture(t!("turn.damaged", format = "WebP"));
    if data.get(0..4) != Some(b"RIFF") || data.get(8..12) != Some(b"WEBP") {
        return Err(damaged_error());
    }
    let riff_end = 8 + u32_at(data, 4, false).ok_or_else(damaged_error)? as usize;
    let riff_data = &data[..data.len().min(riff_end)]; // other data may follow the RIFF data
    let mut chunks = vec![];
    let mut offset = 12;
    while offset + 8 <= riff_data.len() {
        let kind: [u8; 4] = riff_data[offset..offset + 4].try_into().unwrap();
        let len = u32_at(riff_data, offset + 4, false).ok_or_else(damaged_error)? as usize;
        let data = riff_data.get(offset + 8..offset + 8 + len).ok_or_else(damaged_error)?;
        chunks.push((kind, data));
        offset += 8 + len + (len & 1);
    }
    Ok(chunks)
}

fn riff_file(chunks: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut body = b"WEBP".to_vec();
    for (kind, data) in chunks {
        body.extend(kind);
        body.extend((data.len() as u32).to_le_bytes());
        body.extend(data);
        if data.len() & 1 == 1 {
            body.push(0);
        }
    }
    let mut riff_bytes = b"RIFF".to_vec();
    riff_bytes.extend((body.len() as u32).to_le_bytes());
    riff_bytes.extend(body);
    riff_bytes
}

/// WebP's EXIF chunk holds TIFF data, some writers with JPEG's "Exif\0\0" first.
fn tiff_in_webp_exif(exif: &mut [u8]) -> &mut [u8] {
    if exif.starts_with(b"Exif\0\0") { &mut exif[6..] } else { exif }
}

fn turn_webp(data: &[u8], quarter_turns: u32) -> Result<(Option<Vec<u8>>, TurnMethod), Error> {
    let chunks = riff_chunks(data)?;
    if chunks.iter().any(|(kind, _)| kind == b"ANIM" || kind == b"ANMF") {
        return Err(Error::Animated);
    }
    let mut chunks: Vec<([u8; 4], Vec<u8>)> =
        chunks.into_iter().map(|(kind, chunk_data)| (kind, chunk_data.to_vec())).collect();
    let orientation_tag = chunks
        .iter_mut()
        .find(|(kind, _)| kind == b"EXIF")
        .and_then(|(_, chunk_data)| read_orientation_tag(tiff_in_webp_exif(chunk_data)));
    let orientation = Orientation::from_exif(orientation_tag.unwrap_or(1)).then_turn(quarter_turns);
    if orientation == Orientation::UPRIGHT && orientation_tag.is_none_or(|tag| tag == 1) {
        return Ok((None, TurnMethod::Pixels));
    }

    if chunks.iter().any(|(kind, _)| kind == b"VP8L") {
        // Lossless: decoded and saved again, exactly.
        let image =
            image::load_from_memory_with_format(data, ImageFormat::WebP).map_err(bad_picture_error)?;
        let image = orientation.apply(image);
        let (image, color_type) = if image.color().has_alpha() {
            (DynamicImage::ImageRgba8(image.into_rgba8()), image::ExtendedColorType::Rgba8)
        } else {
            (DynamicImage::ImageRgb8(image.into_rgb8()), image::ExtendedColorType::Rgb8)
        };
        let mut encoded = vec![];
        image::codecs::webp::WebPEncoder::new_lossless(&mut encoded)
            .encode(image.as_bytes(), image.width(), image.height(), color_type)
            .map_err(bad_picture_error)?;
        let vp8l = riff_chunks(&encoded)?
            .into_iter()
            .find(|(kind, _)| kind == b"VP8L")
            .map(|(_, chunk_data)| chunk_data.to_vec())
            .ok_or_else(|| bad_picture_error(t!("turn.no_data")))?;
        for (kind, chunk_data) in chunks.iter_mut() {
            match &*kind {
                b"VP8L" => *chunk_data = vp8l.clone(),
                b"VP8X" if chunk_data.len() >= 10 => {
                    chunk_data[4..7].copy_from_slice(&(image.width() - 1).to_le_bytes()[..3]);
                    chunk_data[7..10].copy_from_slice(&(image.height() - 1).to_le_bytes()[..3]);
                }
                b"EXIF" => {
                    let tiff = tiff_in_webp_exif(chunk_data);
                    set_orientation_tag(tiff, 1);
                    unlink_exif_thumbnail(tiff);
                }
                b"XMP " => set_xmp_orientation(chunk_data, 1),
                _ => {}
            }
        }
        return Ok((Some(riff_file(&chunks)), TurnMethod::Pixels));
    }

    // Lossy: the tag only.
    let new_tag = orientation.to_exif();
    match chunks.iter_mut().find(|(kind, _)| kind == b"EXIF") {
        Some((_, chunk_data)) => {
            if !set_orientation_tag(tiff_in_webp_exif(chunk_data), new_tag) {
                return Err(Error::NoOrientationTag);
            }
        }
        None => {
            if !chunks.iter().any(|(kind, _)| kind == b"VP8X") {
                // The simple format has no EXIF: add an extended header, which can say there is some.
                let vp8 = &chunks
                    .iter()
                    .find(|(kind, _)| kind == b"VP8 ")
                    .ok_or_else(|| bad_picture_error(t!("turn.no_data")))?
                    .1;
                let (w, h) = match (u16_at(vp8, 6, false), u16_at(vp8, 8, false)) {
                    (Some(w), Some(h)) => ((w & 0x3FFF) as u32, (h & 0x3FFF) as u32),
                    _ => return Err(bad_picture_error(t!("turn.no_data"))),
                };
                let mut extended_header = vec![0u8; 10];
                extended_header[4..7].copy_from_slice(&(w - 1).to_le_bytes()[..3]);
                extended_header[7..10].copy_from_slice(&(h - 1).to_le_bytes()[..3]);
                chunks.insert(0, (*b"VP8X", extended_header));
            }
            chunks.push((*b"EXIF", exif_with_orientation(new_tag)));
        }
    }
    for (kind, chunk_data) in chunks.iter_mut() {
        match &*kind {
            b"VP8X" => chunk_data[0] |= 0x08, // "has EXIF"
            b"XMP " => set_xmp_orientation(chunk_data, new_tag),
            _ => {}
        }
    }
    Ok((Some(riff_file(&chunks)), TurnMethod::OrientationTag))
}

// --- BMP and TIFF --------------------------------------------------------------------------

/// Moves the stored pixels, whatever their format, to their new places. The headers, masks, palette
/// and colour profile stay.
fn turn_bmp(data: &[u8], quarter_turns: u32) -> Result<(Option<Vec<u8>>, TurnMethod), Error> {
    let damaged_error = || Error::BadPicture(t!("turn.damaged", format = "BMP"));
    let read_u32 = |offset| u32_at(data, offset, false).ok_or_else(damaged_error);
    let (pixels_start, header_len) = (read_u32(10)? as usize, read_u32(14)? as usize);
    let bits_per_pixel = u16_at(data, 28, false).ok_or_else(damaged_error)? as usize;
    // The header is written in below, so it has to be there, before the pixels.
    if pixels_start < header_len.saturating_add(14) {
        return Err(damaged_error());
    }
    // Rows compressed by run lengths (1, 2), JPEG and PNG (4, 5) don't hold plain pixels, and the
    // OS/2 header doesn't have the fields read here. All are rare.
    if header_len < 40
        || !matches!(read_u32(30)?, 0 | 3 | 6)
        || !matches!(bits_per_pixel, 1 | 4 | 8 | 16 | 24 | 32)
    {
        return Err(Error::Unsupported(t!("turn.compressed_bmp")));
    }
    let (w, signed_h) = (read_u32(18)? as i32, read_u32(22)? as i32);
    let (w, h) = (usize::try_from(w).map_err(|_| damaged_error())?, signed_h.unsigned_abs() as usize);
    let stride = |w: usize| (w * bits_per_pixel).div_ceil(32) * 4;
    let pixels_len = stride(w).checked_mul(h).filter(|&len| len > 0).ok_or_else(damaged_error)?;
    let pixels_end = pixels_start.checked_add(pixels_len).ok_or_else(damaged_error)?;
    let mut rows = data.get(pixels_start..pixels_end).ok_or_else(damaged_error)?.to_vec();

    let orientation = Orientation::UPRIGHT.then_turn(quarter_turns);
    let (new_w, new_h) = orientation.new_size(w, h);
    // Rows are stored from the bottom up, unless the height is negative.
    let reverse_if_bottom_up = |rows: &mut Vec<u8>, stride: usize| {
        if signed_h > 0 {
            *rows = rows.chunks(stride).rev().flatten().copied().collect();
        }
    };
    reverse_if_bottom_up(&mut rows, stride(w));
    let mut rows = turn_rows(&rows, stride(w), (w, h), bits_per_pixel, orientation, stride(new_w));
    reverse_if_bottom_up(&mut rows, stride(new_w));

    let mut turned_data = data[..pixels_start].to_vec();
    let mut set_u32 =
        |offset: usize, value: u32| turned_data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    set_u32(18, new_w as u32);
    set_u32(22, (new_h as i32 * signed_h.signum()) as u32);
    if read_u32(34)? != 0 {
        set_u32(34, rows.len() as u32);
    }
    if orientation.swaps_sides() {
        // Pixels per metre across and down.
        set_u32(38, read_u32(42)?);
        set_u32(42, read_u32(38)?);
    }
    // What comes after the pixels (a colour profile) moves when their length changes.
    let moved_offset = |offset: u32| (offset as usize + rows.len()).saturating_sub(pixels_len) as u32;
    if header_len >= 124 && read_u32(126)? as usize + 14 >= pixels_end {
        set_u32(126, moved_offset(read_u32(126)?));
    }
    set_u32(2, (data.len() - pixels_len + rows.len()) as u32);
    turned_data.extend(rows);
    turned_data.extend(&data[pixels_end..]);
    Ok((Some(turned_data), TurnMethod::Pixels))
}

/// Turns every page of the file, each from the way it is shown.
fn turn_tiff(data: &[u8], quarter_turns: u32) -> Result<(Option<Vec<u8>>, TurnMethod), Error> {
    let mut turned_data = data.to_vec();
    let mut next_ifd = first_ifd(data);
    let mut seen_ifd_offsets = std::collections::HashSet::new();
    loop {
        let ifd = next_ifd.ok_or(Error::NoOrientationTag)?;
        let orientation_offset = ifd.orientation_offset.ok_or(Error::NoOrientationTag)?;
        let is_big_endian = ifd.is_big_endian;
        let orientation_tag = u16_at(data, orientation_offset, is_big_endian)
            .filter(|tag| (1..=8).contains(tag))
            .ok_or(Error::NoOrientationTag)?;
        let new_tag = Orientation::from_exif(orientation_tag).then_turn(quarter_turns).to_exif();
        turned_data[orientation_offset..orientation_offset + 2].copy_from_slice(&if is_big_endian {
            new_tag.to_be_bytes()
        } else {
            new_tag.to_le_bytes()
        });
        let next_ifd_offset = u32_at(data, ifd.next_link_offset, is_big_endian).unwrap_or(0) as usize;
        if next_ifd_offset == 0 || !seen_ifd_offsets.insert(next_ifd_offset) {
            return Ok((Some(turned_data), TurnMethod::OrientationTag));
        }
        next_ifd = ifd_at(data, next_ifd_offset, is_big_endian);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{TempDir, turned_image};
    use image::{Rgb, RgbImage, Rgba, RgbaImage};
    use std::path::PathBuf;

    /// A picture whose pixels all differ, so any wrong turn shows.
    fn distinct_pixels(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 7) as u8, (y * 13) as u8, (x * y) as u8, 255 - x as u8]))
    }

    /// The picture as Apertiph shows it (its orientation applied).
    fn pixels_as_shown(path: &Path) -> RgbaImage {
        crate::decode::decode(path).unwrap().frames.remove(0).image
    }

    /// A picture is renamed while it is being turned: only the turned one is left, under its new name.
    #[test]
    fn a_picture_renamed_while_it_is_turned_is_there_once() {
        let temp_dir = TempDir::new("turn-rename");
        let (path, renamed_path) = (temp_dir.path().join("a.png"), temp_dir.path().join("b.png"));
        RgbaImage::from_fn(1500, 1000, |x, y| Rgba([(x * y) as u8, (x ^ y) as u8, x as u8, 255]))
            .save(&path)
            .unwrap();
        let turning_thread = std::thread::spawn({
            let path = path.clone();
            move || turn_file(&path, 1).map(drop)
        });
        std::thread::sleep(std::time::Duration::from_millis(30)); // it has been read
        assert!(crate::fsx::move_file(&path, &renamed_path).is_ok());
        // (Unless it was renamed before it was read: then it isn't turned, and still there once.)
        let was_turned = turning_thread.join().unwrap().is_ok();
        assert_eq!(fs::read_dir(temp_dir.path()).unwrap().count(), 1);
        assert_eq!(image::image_dimensions(&renamed_path).unwrap() == (1000, 1500), was_turned);
    }

    #[test]
    fn orientations_match_exif_and_new_positions() {
        let image = DynamicImage::ImageRgba8(distinct_pixels(3, 2));
        for orientation_tag in 1..=8u16 {
            let orientation = Orientation::from_exif(orientation_tag);
            assert_eq!(orientation.to_exif(), orientation_tag);
            let mut expected = image.clone();
            expected
                .apply_orientation(image::metadata::Orientation::from_exif(orientation_tag as u8).unwrap());
            assert_eq!(orientation.apply(image.clone()), expected, "orientation {orientation_tag}");
            for quarter_turns in 0..4 {
                let turned_orientation = orientation.then_turn(quarter_turns);
                let turned_pixels = turn_pixels(image.as_bytes(), 3, 2, 4, turned_orientation);
                assert_eq!(
                    turned_pixels,
                    turned_orientation.apply(image.clone()).as_bytes(),
                    "orientation {orientation_tag}, {quarter_turns} turns"
                );
            }
        }
    }

    /// Checks that the pictures are the same, except for JPEG's small differences in decoding.
    fn assert_close(first: &RgbaImage, second: &RgbaImage) {
        assert_eq!(first.dimensions(), second.dimensions());
        let total_difference: u64 =
            first.as_raw().iter().zip(second.as_raw()).map(|(x, y)| x.abs_diff(*y) as u64).sum();
        let mean_difference = total_difference / first.as_raw().len() as u64;
        assert!(mean_difference < 3, "mean difference {mean_difference}");
    }

    fn jpeg_file(temp_dir: &TempDir, name: &str, w: u32, h: u32, exif_orientation: Option<u16>) -> PathBuf {
        let image = DynamicImage::ImageRgba8(distinct_pixels(w, h)).into_rgb8();
        let mut jpeg = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&image).unwrap();
        if let Some(orientation_tag) = exif_orientation {
            let mut app1 = b"Exif\0\0".to_vec();
            app1.extend(exif_with_orientation(orientation_tag));
            let mut segment = vec![0xFF, 0xE1];
            segment.extend(((app1.len() + 2) as u16).to_be_bytes());
            segment.extend(app1);
            jpeg.splice(2..2, segment);
        }
        let path = temp_dir.path().join(name);
        fs::write(&path, jpeg).unwrap();
        path
    }

    fn jpeg_orientation(path: &Path) -> Option<u16> {
        let data = fs::read(path).unwrap();
        jpeg_segments(&data)
            .into_iter()
            .find(|(marker, range)| *marker == 0xE1 && data[range.clone()].starts_with(b"Exif\0\0"))
            .and_then(|(_, range)| read_orientation_tag(&data[range.start + 6..range.end]))
    }

    #[test]
    fn jpeg_turns_without_loss() {
        let temp_dir = TempDir::new("turn-jpeg");
        let path = jpeg_file(&temp_dir, "a.jpg", 64, 48, None);
        let before = pixels_as_shown(&path);
        assert_eq!(turn_file(&path, 1).unwrap(), TurnMethod::Pixels);
        let turned_once = pixels_as_shown(&path);
        assert_eq!(turned_once.dimensions(), (48, 64));
        // Close to the picture turned (JPEG's own decoding differs a little at the edges)...
        assert_close(&turned_once, &turned_image(&before, 1));
        // ...and four turns give back the very same pixels.
        for _ in 0..3 {
            turn_file(&path, 1).unwrap();
        }
        assert_eq!(pixels_as_shown(&path), before);
    }

    #[test]
    fn jpeg_counts_the_camera_orientation() {
        let temp_dir = TempDir::new("turn-jpeg-exif");
        let path = jpeg_file(&temp_dir, "a.jpg", 64, 48, Some(6));
        let before = pixels_as_shown(&path);
        assert_eq!(before.dimensions(), (48, 64));
        turn_file(&path, 3).unwrap(); // back to the way it was stored
        assert_eq!(jpeg_orientation(&path), Some(1));
        assert_eq!(pixels_as_shown(&path).dimensions(), (64, 48));
        turn_file(&path, 1).unwrap();
        assert_eq!(jpeg_orientation(&path), Some(1));
        assert_close(&pixels_as_shown(&path), &before);
    }

    #[test]
    fn jpeg_odd_size_is_trimmed() {
        let temp_dir = TempDir::new("turn-jpeg-trim");
        let path = jpeg_file(&temp_dir, "a.jpg", 70, 50, None);
        assert_eq!(turn_file(&path, 1).unwrap(), TurnMethod::Trimmed { left: 2, top: 0 });
        assert_eq!(pixels_as_shown(&path).dimensions(), (48, 70));
        // Whatever the camera's orientation, the strip is gone where `TurnMethod::Trimmed` says.
        for orientation_tag in 1..=8 {
            for quarter_turns in 1..4 {
                let path = jpeg_file(
                    &temp_dir,
                    &format!("{orientation_tag}-{quarter_turns}.jpg"),
                    70,
                    50,
                    Some(orientation_tag),
                );
                let untrimmed = turned_image(&pixels_as_shown(&path), quarter_turns);
                let (left, top) = match turn_file(&path, quarter_turns).unwrap() {
                    TurnMethod::Trimmed { left, top } => (left, top),
                    _ => (0, 0),
                };
                let (w, h) = (untrimmed.width() - left, untrimmed.height() - top);
                assert_close(
                    &pixels_as_shown(&path),
                    &image::imageops::crop_imm(&untrimmed, left, top, w, h).to_image(),
                );
            }
        }
    }

    #[test]
    fn jpeg_with_a_video_is_left_alone() {
        let temp_dir = TempDir::new("turn-jpeg-motion");
        let path = jpeg_file(&temp_dir, "a.jpg", 64, 48, None);
        let mut data = fs::read(&path).unwrap();
        data.extend(b"\0\0\0\x18ftypmp42 a video");
        fs::write(&path, &data).unwrap();
        assert!(matches!(turn_file(&path, 1), Err(Error::HasExtraContent)));
        assert_eq!(fs::read(&path).unwrap(), data);
    }

    #[test]
    fn png_keeps_depth_palette_and_chunks() {
        let temp_dir = TempDir::new("turn-png");
        // 16-bit RGBA with a text chunk.
        let path = temp_dir.path().join("deep.png");
        {
            let mut png_data = vec![];
            let mut encoder = png::Encoder::new(&mut png_data, 5, 3);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Sixteen);
            encoder.add_text_chunk("Comment".into(), "kept".into()).unwrap();
            let mut writer = encoder.write_header().unwrap();
            let samples: Vec<u8> = (0..5 * 3 * 8).map(|i| (i * 37 % 251) as u8).collect();
            writer.write_image_data(&samples).unwrap();
            writer.finish().unwrap();
            fs::write(&path, png_data).unwrap();
        }
        let before = image::open(&path).unwrap();
        turn_file(&path, 1).unwrap();
        let after = image::open(&path).unwrap();
        assert_eq!(after.color(), before.color());
        assert_eq!(after, before.rotate90());
        assert!(fs::read(&path).unwrap().windows(4).any(|w| w == b"kept"));

        // 2-bit palette, an odd width.
        let path = temp_dir.path().join("indexed.png");
        let palette_indices: Vec<u8> = (0..7 * 3).map(|i| (i % 4) as u8).collect();
        {
            let mut png_data = vec![];
            let mut encoder = png::Encoder::new(&mut png_data, 7, 3);
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_depth(png::BitDepth::Two);
            encoder.set_palette(vec![0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255]);
            let mut writer = encoder.write_header().unwrap();
            let stride = 2; // 7 pixels × 2 bits
            let mut packed = vec![0u8; stride * 3];
            for (i, palette_index) in palette_indices.iter().enumerate() {
                let (x, y) = (i % 7, i / 7);
                packed[y * stride + x / 4] |= palette_index << (6 - 2 * (x % 4));
            }
            writer.write_image_data(&packed).unwrap();
            writer.finish().unwrap();
            fs::write(&path, png_data).unwrap();
        }
        let before = image::open(&path).unwrap();
        turn_file(&path, 3).unwrap();
        assert_eq!(image::open(&path).unwrap(), before.rotate270());
        let mut decoder = png::Decoder::new(Cursor::new(fs::read(&path).unwrap()));
        decoder.set_transformations(png::Transformations::IDENTITY);
        let reader = decoder.read_info().unwrap();
        assert_eq!(
            (reader.info().color_type, reader.info().bit_depth),
            (png::ColorType::Indexed, png::BitDepth::Two)
        );
    }

    #[test]
    fn webp_lossless_turns_exactly() {
        let temp_dir = TempDir::new("turn-webp");
        let path = temp_dir.path().join("a.webp");
        let image = distinct_pixels(9, 4);
        let mut webp_data = vec![];
        image::codecs::webp::WebPEncoder::new_lossless(&mut webp_data)
            .encode(image.as_raw(), 9, 4, image::ExtendedColorType::Rgba8)
            .unwrap();
        fs::write(&path, webp_data).unwrap();
        assert_eq!(turn_file(&path, 1).unwrap(), TurnMethod::Pixels);
        assert_eq!(pixels_as_shown(&path), turned_image(&image, 1));
    }

    #[test]
    fn webp_lossy_gets_a_tag() {
        // Only the container matters here: a VP8 chunk with a frame header saying 30 × 20.
        let mut vp8 = vec![0u8; 10];
        vp8[3..6].copy_from_slice(&[0x9D, 0x01, 0x2A]);
        vp8[6..8].copy_from_slice(&30u16.to_le_bytes());
        vp8[8..10].copy_from_slice(&20u16.to_le_bytes());
        let webp_data = riff_file(&[(*b"VP8 ", vp8)]);
        let (turned_data, method) = turn_webp(&webp_data, 1).unwrap();
        assert_eq!(method, TurnMethod::OrientationTag);
        let turned_data = turned_data.unwrap();
        let chunks = riff_chunks(&turned_data).unwrap();
        assert_eq!(chunks[0].0, *b"VP8X");
        assert_eq!(chunks[0].1[0] & 0x08, 0x08);
        assert_eq!(u32::from_le_bytes([chunks[0].1[4], chunks[0].1[5], chunks[0].1[6], 0]), 29);
        let exif = chunks.iter().find(|(kind, _)| kind == b"EXIF").unwrap().1;
        assert_eq!(read_orientation_tag(exif), Some(6));
        // Again: from 6, one more to the right.
        let (turned_twice, _) = turn_webp(&turned_data, 1).unwrap();
        let chunks = riff_chunks(turned_twice.as_ref().unwrap()).unwrap();
        assert_eq!(read_orientation_tag(chunks.iter().find(|(kind, _)| kind == b"EXIF").unwrap().1), Some(3));
    }

    #[test]
    fn bmp_turns() {
        let temp_dir = TempDir::new("turn-bmp");
        let path = temp_dir.path().join("a.bmp");
        let image = RgbImage::from_fn(5, 2, |x, y| Rgb([x as u8 * 40, y as u8 * 90, 7]));
        image.save(&path).unwrap();
        turn_file(&path, 2).unwrap();
        assert_eq!(
            image::open(&path).unwrap().into_rgb8(),
            DynamicImage::ImageRgb8(image).rotate180().into_rgb8()
        );
    }

    /// BMPs of every depth keep their palette, resolution, colour profile and size.
    #[test]
    fn bmp_keeps_its_other_data() {
        let temp_dir = TempDir::new("turn-bmp-data");
        let path = temp_dir.path().join("a.bmp");
        for (bits_per_pixel, w, top_down) in [
            (1, 13, false),
            (4, 5, false),
            (8, 5, true),
            (16, 5, false),
            (24, 5, false),
            (24, 6, true),
            (32, 5, false),
        ] {
            let (h, profile) = (3usize, b"a made-up profile");
            let palette_len = if bits_per_pixel <= 8 { 1usize << bits_per_pixel } else { 0 };
            let pixels_start = 14 + 124 + palette_len * 4;
            let pixels_len = (w * bits_per_pixel as usize).div_ceil(32) * 4 * h;
            let mut bmp = b"BM".to_vec();
            bmp.extend(((pixels_start + pixels_len + profile.len()) as u32).to_le_bytes());
            bmp.extend([0; 4]);
            for value in
                [pixels_start as u32, 124, w as u32, if top_down { -(h as i32) as u32 } else { h as u32 }]
            {
                bmp.extend(value.to_le_bytes());
            }
            bmp.extend(1u16.to_le_bytes());
            bmp.extend((bits_per_pixel as u16).to_le_bytes());
            for value in [0, pixels_len as u32, 3000, 5000, palette_len as u32, 0] {
                bmp.extend(value.to_le_bytes());
            }
            bmp.resize(14 + 124, 0);
            bmp[126..130].copy_from_slice(&((pixels_start + pixels_len - 14) as u32).to_le_bytes());
            bmp[130..134].copy_from_slice(&(profile.len() as u32).to_le_bytes());
            bmp.extend((0..palette_len).flat_map(|i| [(i * 37) as u8, (i * 91) as u8, (i * 151) as u8, 0]));
            bmp.extend((0..pixels_len).map(|i| (i * 73 + i / 3) as u8));
            bmp.extend(profile);
            // The unused ends of rows are 0, as Apertiph writes them.
            let used_bits = w * bits_per_pixel as usize;
            for row in bmp[pixels_start..pixels_start + pixels_len].chunks_mut(pixels_len / h) {
                for bit in used_bits..row.len() * 8 {
                    row[bit / 8] &= !(0x80 >> (bit % 8));
                }
            }
            std::fs::write(&path, &bmp).unwrap();
            let before = pixels_as_shown(&path);
            turn_file(&path, 1).unwrap();
            let case = format!("{bits_per_pixel} bits, top down: {top_down}");
            assert_eq!(pixels_as_shown(&path), turned_image(&before, 1), "{case}");
            let after = std::fs::read(&path).unwrap();
            assert_eq!(u32_at(&after, 38, false), Some(5000), "{case}");
            assert_eq!(u32_at(&after, 2, false), Some(after.len() as u32), "{case}");
            assert_eq!(after[138..pixels_start], bmp[138..pixels_start], "{case}");
            assert_eq!(&after[u32_at(&after, 126, false).unwrap() as usize + 14..], profile, "{case}");
            turn_file(&path, 3).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), bmp, "{case}: there and back");
        }
        // Pixels that begin inside the header: damaged, and no reason to panic.
        let good_bmp = std::fs::read(&path).unwrap();
        let mut damaged = good_bmp.clone();
        damaged[10..14].copy_from_slice(&20u32.to_le_bytes());
        std::fs::write(&path, &damaged).unwrap();
        assert!(matches!(turn_file(&path, 1), Err(Error::BadPicture(_))));
        assert_eq!(std::fs::read(&path).unwrap(), damaged);
        // Compressed: refused, not changed into something else.
        let mut compressed = good_bmp;
        compressed[30] = 1;
        std::fs::write(&path, &compressed).unwrap();
        assert!(matches!(turn_file(&path, 1), Err(Error::Unsupported(_) | Error::BadPicture(_))));
        assert_eq!(std::fs::read(&path).unwrap(), compressed);
    }

    #[test]
    fn every_page_of_a_tiff_turns() {
        // Two pages that hold only an orientation: 6 and 1.
        let mut tiff = exif_with_orientation(6);
        let second_ifd_offset = tiff.len() as u32;
        tiff.extend(&exif_with_orientation(1)[8..]);
        let first_link_offset = second_ifd_offset as usize - 4;
        tiff[first_link_offset..first_link_offset + 4].copy_from_slice(&second_ifd_offset.to_le_bytes());
        let (turned_data, method) = turn_tiff(&tiff, 1).unwrap();
        let turned_data = turned_data.unwrap();
        assert_eq!(method, TurnMethod::OrientationTag);
        assert_eq!(read_orientation_tag(&turned_data), Some(3));
        let page = ifd_at(&turned_data, second_ifd_offset as usize, false).unwrap();
        assert_eq!(u16_at(&turned_data, page.orientation_offset.unwrap(), false), Some(6));
        // One without the tag: none is turned.
        let mut tiff_without_tag = tiff.clone();
        tiff_without_tag[second_ifd_offset as usize + 2] = 0x13;
        assert!(matches!(turn_tiff(&tiff_without_tag, 1), Err(Error::NoOrientationTag)));
        // Pages that link in a circle.
        let last_link_offset = tiff.len() - 4;
        tiff[last_link_offset..].copy_from_slice(&second_ifd_offset.to_le_bytes());
        assert!(turn_tiff(&tiff, 1).is_ok());
    }

    #[test]
    fn what_follows_the_picture_is_kept() {
        let temp_dir = TempDir::new("turn-after");
        let image = distinct_pixels(16, 32);
        for name in ["a.png", "a.jpg", "a.webp"] {
            let path = temp_dir.path().join(name);
            DynamicImage::ImageRgba8(image.clone()).into_rgb8().save(&path).unwrap();
            let mut file_bytes = fs::read(&path).unwrap();
            file_bytes.extend(b"another program's notes");
            fs::write(&path, &file_bytes).unwrap();
            turn_file(&path, 1).unwrap();
            let after = fs::read(&path).unwrap();
            assert!(after.ends_with(b"another program's notes"), "{name}");
            assert_eq!(after.windows(9).filter(|window| window == b"program's").count(), 1, "{name}");
            assert_eq!(pixels_as_shown(&path).dimensions(), (32, 16), "{name}");
        }
    }

    #[test]
    fn xmp_orientation_is_set() {
        let mut xmp =
            br#"<x tiff:Orientation="6"/><tiff:Orientation>8</tiff:Orientation> tiff:Orientation="12""#
                .to_vec();
        set_xmp_orientation(&mut xmp, 1);
        assert_eq!(
            xmp,
            br#"<x tiff:Orientation="1"/><tiff:Orientation>1</tiff:Orientation> tiff:Orientation="12""#
                .to_vec()
        );
    }

    /// Cut-off EXIF data: no orientation, and nothing written past its end.
    #[test]
    fn truncated_exif_is_left_alone() {
        let exif = exif_with_orientation(6);
        for len in 0..exif.len() {
            let mut cut_exif = exif[..len].to_vec();
            assert_eq!(read_orientation_tag(&cut_exif), None, "{len} bytes");
            assert!(!set_orientation_tag(&mut cut_exif, 1), "{len} bytes");
            unlink_exif_thumbnail(&mut cut_exif);
        }
        assert_eq!(read_orientation_tag(&exif), Some(6));
    }

    #[test]
    fn other_formats_are_refused() {
        let temp_dir = TempDir::new("turn-gif");
        let path = temp_dir.path().join("a.gif");
        RgbaImage::from_pixel(2, 2, Rgba([1, 2, 3, 255])).save(&path).unwrap();
        assert!(!can_turn(&path));
        assert!(matches!(turn_file(&path, 1), Err(Error::Unsupported(format)) if format == "GIF"));
    }
}
