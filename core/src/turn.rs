//! Turning picture files for good, so that every app shows them turned. Nothing is lost:
//! - JPEG: libjpeg-turbo's lossless transform (the picture's blocks are moved, not decoded and
//!   saved again); the EXIF orientation is then set to "normal".
//! - PNG, lossless WebP, BMP: the pixels are saved turned, which these formats do without loss;
//!   every other chunk (text, colour profile, EXIF) is kept.
//! - Lossy WebP and TIFF: only their orientation tag changes (saving lossy WebP again would cost
//!   quality; TIFF keeps its metadata in the file's own structure). Some apps ignore the tag.
//!
//! A camera's orientation tag counts: a picture is turned from the way Apertiph shows it.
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
    Extra,
    #[error("{}", t!("turn.no_tag"))]
    NoTag,
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Picture(String),
}

fn picture_err(e: impl std::fmt::Display) -> Error {
    Error::Picture(e.to_string())
}

/// How a file was turned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    /// Its pixels, without any loss.
    Pixels,
    /// Its pixels, without loss, but a JPEG whose size isn't a whole number of blocks lost a
    /// strip of a few pixels: this many at its left and top edge, as it shows now.
    Trimmed { left: u32, top: u32 },
    /// Only its orientation tag.
    Tag,
}

/// Whether Apertiph can turn the file (by its name, else its first bytes; the whole file is checked
/// when turning).
pub fn can_turn(path: &Path) -> bool {
    let format = ImageFormat::from_path(path).ok().or_else(|| crate::folder::format_by_content(path));
    matches!(
        format,
        Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Bmp | ImageFormat::Tiff)
    )
}

/// Turns the picture at `path` by `quarters` quarter turns clockwise (3: one to the left).
pub fn turn_file(path: &Path, quarters: u32) -> Result<How, Error> {
    let _alone = crate::fsx::change_files();
    let path = fs::canonicalize(path)?; // a link: turn the picture it points to, keep the link
    if crate::heif::kind(&path).is_some() || crate::raw::is_raw(&path) {
        return Err(Error::Unsupported(
            crate::decode::name_by_path(&path).map(str::to_string).unwrap_or_else(|| t!("turn.these")),
        ));
    }
    let read = fs::metadata(&path)?;
    let data = fs::read(&path)?;
    let format = image::guess_format(&data).map_err(picture_err)?;
    // (Of a TIFF only the tag is changed: any size goes.)
    let _room = match format {
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Bmp => {
            Some(crate::decode::room_for_file(&path).map_err(Error::Picture)?)
        }
        _ => None,
    };
    let (out, how) = match format {
        ImageFormat::Jpeg => jpeg(&data, quarters)?,
        ImageFormat::Png => png(&data, quarters)?,
        ImageFormat::WebP => webp(&data, quarters)?,
        ImageFormat::Bmp => bmp(&data, quarters)?,
        ImageFormat::Tiff => tiff(&data, quarters)?,
        f => return Err(Error::Unsupported(crate::decode::format_name(f).to_string())),
    };
    if let Some(mut out) = out {
        out.extend(after_picture(format, &data));
        crate::fsx::write_changed(&path, &out, &read)?;
    }
    Ok(how)
}

/// What some programs put behind the end of the picture in its file: kept, though Apertiph can't
/// know what it is.
fn after_picture(format: ImageFormat, data: &[u8]) -> &[u8] {
    let end = match format {
        ImageFormat::Jpeg => jpeg_end(data),
        ImageFormat::Png => {
            png_chunks(data).ok().map(|chunks| 8 + chunks.iter().map(|c| c.raw.len()).sum::<usize>())
        }
        ImageFormat::WebP => u32_at(data, 4, false).map(|len| 8 + (len as usize).next_multiple_of(2)),
        _ => None, // BMP and TIFF: all of the file is kept as it is
    };
    end.and_then(|end| data.get(end..)).unwrap_or_default()
}

// --- turns and mirrors ---------------------------------------------------------------------

/// A mirror (left to right) if `flip`, then `quarter` quarter turns clockwise. The eight EXIF
/// orientations are these eight.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Op {
    quarter: u8,
    flip: bool,
}

impl Op {
    const NONE: Op = Op { quarter: 0, flip: false };

    /// What showing a picture with this EXIF orientation does to its stored pixels.
    fn from_exif(v: u16) -> Op {
        let (quarter, flip) = match v {
            2 => (0, true),
            3 => (2, false),
            4 => (2, true),
            5 => (3, true),
            6 => (1, false),
            7 => (1, true),
            8 => (3, false),
            _ => (0, false),
        };
        Op { quarter, flip }
    }

    fn to_exif(self) -> u16 {
        match (self.quarter, self.flip) {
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

    /// This, then `quarters` more quarter turns clockwise.
    fn then_turn(self, quarters: u32) -> Op {
        Op { quarter: ((self.quarter as u32 + quarters) % 4) as u8, ..self }
    }

    fn swaps_sides(self) -> bool {
        self.quarter % 2 == 1
    }

    fn apply(self, img: DynamicImage) -> DynamicImage {
        let img = if self.flip { img.fliph() } else { img };
        match self.quarter {
            1 => img.rotate90(),
            2 => img.rotate180(),
            3 => img.rotate270(),
            _ => img,
        }
    }

    /// Where pixel (x, y) of a w × h picture goes, and the new size.
    fn place(self, x: usize, y: usize, w: usize, h: usize) -> (usize, usize) {
        let x = if self.flip { w - 1 - x } else { x };
        match self.quarter {
            1 => (h - 1 - y, x),
            2 => (w - 1 - x, h - 1 - y),
            3 => (y, w - 1 - x),
            _ => (x, y),
        }
    }

    fn size(self, w: usize, h: usize) -> (usize, usize) {
        if self.swaps_sides() { (h, w) } else { (w, h) }
    }
}

/// Moves whole pixels of `bytes` bytes each; rows have no padding.
fn transform_raw(src: &[u8], w: usize, h: usize, bytes: usize, op: Op) -> Vec<u8> {
    let (nw, _) = op.size(w, h);
    let mut out = vec![0; src.len()];
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = op.place(x, y, w, h);
            let (from, to) = ((y * w + x) * bytes, (ny * nw + nx) * bytes);
            out[to..to + bytes].copy_from_slice(&src[from..from + bytes]);
        }
    }
    out
}

/// The same for rows of `stride` bytes with `bits` bits a pixel (pixels smaller than a byte: the
/// first one in the highest bits, as PNG and BMP have them). The new rows have `new_stride` bytes.
fn turn_rows(
    rows: &[u8],
    stride: usize,
    (w, h): (usize, usize),
    bits: usize,
    op: Op,
    new_stride: usize,
) -> Vec<u8> {
    let (nw, nh) = op.size(w, h);
    let rows = rows.chunks(stride).take(h);
    let mut out = vec![0; new_stride * nh];
    if bits >= 8 {
        let tight: Vec<u8> = rows.flat_map(|r| &r[..w * bits / 8]).copied().collect();
        let turned = transform_raw(&tight, w, h, bits / 8, op);
        for (new, row) in out.chunks_mut(new_stride).zip(turned.chunks(nw * bits / 8)) {
            new[..row.len()].copy_from_slice(row);
        }
        return out;
    }
    // One byte for each pixel while turning, packed again after.
    let place = |x: usize| (x * bits / 8, 8 - bits - (x * bits % 8));
    let mut one = Vec::with_capacity(w * h);
    for r in rows {
        one.extend((0..w).map(place).map(|(byte, shift)| (r[byte] >> shift) & ((1 << bits) - 1) as u8));
    }
    let turned = transform_raw(&one, w, h, 1, op);
    for (new, row) in out.chunks_mut(new_stride).zip(turned.chunks(nw)) {
        for (x, pixel) in row.iter().enumerate() {
            let (byte, shift) = place(x);
            new[byte] |= pixel << shift;
        }
    }
    out
}

// --- EXIF and XMP --------------------------------------------------------------------------

/// Reads TIFF-structured data (an EXIF block, or a TIFF file): where IFD0's orientation value
/// is, and where its link to the next IFD (the EXIF thumbnail's) is.
struct TiffDir {
    big_endian: bool,
    orientation_at: Option<usize>,
    next_link_at: usize,
}

fn u16_at(d: &[u8], at: usize, be: bool) -> Option<u16> {
    let b: [u8; 2] = d.get(at..at + 2)?.try_into().ok()?;
    Some(if be { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
}

fn u32_at(d: &[u8], at: usize, be: bool) -> Option<u32> {
    let b: [u8; 4] = d.get(at..at + 4)?.try_into().ok()?;
    Some(if be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
}

fn tiff_dir(d: &[u8]) -> Option<TiffDir> {
    let be = match d.get(0..4)? {
        b"II*\0" => false,
        b"MM\0*" => true,
        _ => return None,
    };
    tiff_dir_at(d, u32_at(d, 4, be)? as usize, be)
}

fn tiff_dir_at(d: &[u8], ifd: usize, be: bool) -> Option<TiffDir> {
    let n = u16_at(d, ifd, be)? as usize;
    let mut orientation_at = None;
    for i in 0..n {
        let e = ifd + 2 + 12 * i;
        // Orientation: tag 0x0112, a SHORT (type 3), one of them, in the entry itself.
        if u16_at(d, e, be)? == 0x0112 && u16_at(d, e + 2, be)? == 3 {
            orientation_at = Some(e + 8);
        }
    }
    let next_link_at = ifd + 2 + 12 * n;
    d.get(next_link_at..next_link_at + 4)?;
    Some(TiffDir { big_endian: be, orientation_at, next_link_at })
}

fn orientation(tiff: &[u8]) -> Option<u16> {
    let t = tiff_dir(tiff)?;
    u16_at(tiff, t.orientation_at?, t.big_endian).filter(|v| (1..=8).contains(v))
}

/// Sets the orientation in place; false if there is none to set.
fn set_orientation(tiff: &mut [u8], v: u16) -> bool {
    let Some(t) = tiff_dir(tiff) else { return false };
    let Some(at) = t.orientation_at else { return false };
    let b = if t.big_endian { v.to_be_bytes() } else { v.to_le_bytes() };
    tiff[at..at + 2].copy_from_slice(&b);
    true
}

/// Cuts the link to the EXIF thumbnail: it shows the picture the old way round, and file
/// managers that show it would show it so.
fn drop_exif_thumbnail(tiff: &mut [u8]) {
    if let Some(t) = tiff_dir(tiff) {
        tiff[t.next_link_at..t.next_link_at + 4].fill(0);
    }
}

/// EXIF data holding only an orientation (little-endian TIFF, one entry).
fn exif_with_orientation(v: u16) -> Vec<u8> {
    let mut d = b"II*\0".to_vec();
    d.extend(8u32.to_le_bytes());
    d.extend(1u16.to_le_bytes());
    d.extend(0x0112u16.to_le_bytes());
    d.extend(3u16.to_le_bytes());
    d.extend(1u32.to_le_bytes());
    d.extend(v.to_le_bytes());
    d.extend([0, 0]);
    d.extend(0u32.to_le_bytes());
    d
}

/// Sets every `tiff:Orientation` in XMP (darktable, Lightroom and others write one) to `v`, in
/// place: a digit for a digit.
fn set_xmp_orientation(xmp: &mut [u8], v: u16) {
    const NAME: &[u8] = b"tiff:Orientation";
    let mut i = 0;
    while let Some(at) = xmp[i..].windows(NAME.len()).position(|w| w == NAME).map(|p| p + i) {
        let mut j = at + NAME.len();
        while j < xmp.len() && matches!(xmp[j], b'=' | b'"' | b'\'' | b'>' | b' ' | b'\t' | b'\r' | b'\n') {
            j += 1;
        }
        let single_digit = xmp.get(j).is_some_and(|c| (b'1'..=b'8').contains(c))
            && !xmp.get(j + 1).is_some_and(u8::is_ascii_digit);
        if single_digit {
            xmp[j] = b'0' + v as u8;
        }
        i = j.max(at + 1);
    }
}

const XMP_JPEG: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

// --- JPEG ----------------------------------------------------------------------------------

/// The marker segments before the picture data: (marker, payload).
fn jpeg_segments(d: &[u8]) -> Vec<(u8, Range<usize>)> {
    let mut out = vec![];
    let mut i = 2;
    while i + 4 <= d.len() && d[i] == 0xFF {
        let m = d[i + 1];
        if m == 0xFF {
            i += 1; // fill byte
            continue;
        }
        if m == 0xDA || m == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize;
        if len < 2 || i + 2 + len > d.len() {
            break;
        }
        out.push((m, i + 4..i + 2 + len));
        i += 2 + len;
    }
    out
}

/// Where the JPEG's first picture ends (after its EOI marker).
fn jpeg_end(d: &[u8]) -> Option<usize> {
    let mut i = 2;
    loop {
        // A marker segment.
        while *d.get(i)? == 0xFF && *d.get(i + 1)? == 0xFF {
            i += 1;
        }
        if *d.get(i)? != 0xFF {
            return None;
        }
        let m = *d.get(i + 1)?;
        if m == 0xD9 {
            return Some(i + 2);
        }
        let len = u16::from_be_bytes([*d.get(i + 2)?, *d.get(i + 3)?]) as usize;
        i += 2 + len;
        if m != 0xDA {
            continue;
        }
        // Picture data, up to the next marker that isn't a stuffed byte or a restart.
        loop {
            let ff = d.get(i..)?.iter().position(|&b| b == 0xFF)? + i;
            match *d.get(ff + 1)? {
                0x00 | 0xD0..=0xD7 | 0xFF => i = ff + 1,
                _ => {
                    i = ff;
                    break;
                }
            }
        }
    }
}

fn jpeg(data: &[u8], quarters: u32) -> Result<(Option<Vec<u8>>, How), Error> {
    let segments = jpeg_segments(data);
    let is_exif = |(m, r): &(u8, Range<usize>)| *m == 0xE1 && data[r.clone()].starts_with(b"Exif\0\0");
    // A second picture (MPF: depth maps, previews) or a video after the first (motion photos).
    let mpf = segments.iter().any(|(m, r)| *m == 0xE2 && data[r.clone()].starts_with(b"MPF\0"));
    let rest = jpeg_end(data).map_or(&[][..], |end| &data[end..]);
    let more = rest.windows(3).any(|w| w == [0xFF, 0xD8, 0xFF]) || rest.windows(4).any(|w| w == b"ftyp");
    if mpf || more {
        return Err(Error::Extra);
    }
    let shown =
        segments.iter().find(|s| is_exif(s)).and_then(|(_, r)| orientation(&data[r.start + 6..r.end]));
    let op = Op::from_exif(shown.unwrap_or(1)).then_turn(quarters);
    if op == Op::NONE && shown.is_none_or(|v| v == 1) {
        return Ok((None, How::Pixels));
    }
    use turbojpeg::TransformOp as T;
    let top = match (op.quarter, op.flip) {
        (0, false) => T::None,
        (1, false) => T::Rot90,
        (2, false) => T::Rot180,
        (3, false) => T::Rot270,
        (0, true) => T::Hflip,
        (1, true) => T::Transverse,
        (2, true) => T::Vflip,
        _ => T::Transpose,
    };
    // Perfect if the size allows; else the strip of partial blocks at the edge goes.
    let mut t = turbojpeg::Transform::op(top);
    t.perfect = true;
    t.optimize = true; // as small as the file was
    let (mut out, how) = match turbojpeg::transform(&t, data) {
        Ok(out) => (out.to_vec(), How::Pixels),
        Err(_) => {
            t.perfect = false;
            t.trim = true;
            let out = turbojpeg::transform(&t, data).map_err(picture_err)?.to_vec();
            // The partial blocks are at the stored right and bottom edges, and stay there unless
            // the transform mirrors that side: then they would come first, which JPEG can't do.
            let size = |d: &[u8]| turbojpeg::read_header(d).map(|h| (h.width, h.height)).map_err(picture_err);
            let ((w, h), (new_w, new_h)) = (size(data)?, size(&out)?);
            let (full_w, full_h) = op.size(w, h);
            (out, How::Trimmed { left: (full_w - new_w) as u32, top: (full_h - new_h) as u32 })
        }
    };
    for (m, r) in jpeg_segments(&out) {
        let seg = &mut out[r];
        if m == 0xE1 && seg.starts_with(b"Exif\0\0") {
            set_orientation(&mut seg[6..], 1);
            drop_exif_thumbnail(&mut seg[6..]);
        } else if m == 0xE1 && seg.starts_with(XMP_JPEG) {
            set_xmp_orientation(seg, 1);
        }
    }
    Ok((Some(out), how))
}

// --- PNG -----------------------------------------------------------------------------------

struct Chunk<'a> {
    kind: [u8; 4],
    data: &'a [u8],
    /// The whole chunk: length, kind, data, CRC.
    raw: &'a [u8],
}

fn png_chunks(d: &[u8]) -> Result<Vec<Chunk<'_>>, Error> {
    let bad = || Error::Picture(t!("turn.damaged", format = "PNG"));
    if d.get(0..8) != Some(b"\x89PNG\r\n\x1a\n") {
        return Err(bad());
    }
    let mut out = vec![];
    let mut i = 8;
    while i < d.len() {
        let len = u32_at(d, i, true).ok_or_else(bad)? as usize;
        let end = i.checked_add(12 + len).filter(|&e| e <= d.len()).ok_or_else(bad)?;
        let kind: [u8; 4] = d[i + 4..i + 8].try_into().unwrap();
        out.push(Chunk { kind, data: &d[i + 8..i + 8 + len], raw: &d[i..end] });
        i = end;
        if &kind == b"IEND" {
            break;
        }
    }
    Ok(out)
}

fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = !0u32;
    for p in parts {
        for &b in *p {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
    }
    !c
}

fn put_chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(kind);
    out.extend(data);
    out.extend(crc32(&[kind, data]).to_be_bytes());
}

fn png(data: &[u8], quarters: u32) -> Result<(Option<Vec<u8>>, How), Error> {
    let chunks = png_chunks(data)?;
    if chunks.iter().any(|c| &c.kind == b"acTL") {
        return Err(Error::Animated);
    }
    let shown = chunks.iter().find(|c| &c.kind == b"eXIf").and_then(|c| orientation(c.data));
    let op = Op::from_exif(shown.unwrap_or(1)).then_turn(quarters);
    if op == Op::NONE && shown.is_none_or(|v| v == 1) {
        return Ok((None, How::Pixels));
    }

    // The samples as stored (palette indices stay indices, 16 bits stay 16 bits).
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_transformations(png::Transformations::IDENTITY);
    let mut reader = decoder.read_info().map_err(picture_err)?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or_else(|| picture_err(t!("turn.too_big")))?];
    let frame = reader.next_frame(&mut buf).map_err(picture_err)?;
    let (w, h) = (frame.width as usize, frame.height as usize);
    let (color, depth) = (frame.color_type, frame.bit_depth);
    let bits = color.samples() * depth as usize;
    let palette = reader.info().palette.as_ref().map(|p| p.to_vec());
    let (nw, nh) = op.size(w, h);
    let turned = turn_rows(&buf, frame.line_size, (w, h), bits, op, (nw * bits).div_ceil(8));

    // New picture data from the png crate; every other chunk is the file's own.
    let mut fresh = vec![];
    {
        let mut enc = png::Encoder::new(&mut fresh, nw as u32, nh as u32);
        enc.set_color(color);
        enc.set_depth(depth);
        if let Some(p) = palette {
            enc.set_palette(p);
        }
        let mut wr = enc.write_header().map_err(picture_err)?;
        wr.write_image_data(&turned).map_err(picture_err)?;
        wr.finish().map_err(picture_err)?;
    }
    let fresh_chunks = png_chunks(&fresh)?;
    let mut out = data[..8].to_vec();
    let mut idat_done = false;
    for c in &chunks {
        match &c.kind {
            b"IHDR" => {
                let mut d = c.data.to_vec();
                d[0..4].copy_from_slice(&(nw as u32).to_be_bytes());
                d[4..8].copy_from_slice(&(nh as u32).to_be_bytes());
                d[12] = 0; // not interlaced any more
                put_chunk(&mut out, b"IHDR", &d);
            }
            b"IDAT" if !idat_done => {
                idat_done = true;
                for f in fresh_chunks.iter().filter(|f| &f.kind == b"IDAT") {
                    out.extend(f.raw);
                }
            }
            b"IDAT" => {}
            b"eXIf" => {
                let mut d = c.data.to_vec();
                set_orientation(&mut d, 1);
                drop_exif_thumbnail(&mut d);
                put_chunk(&mut out, b"eXIf", &d);
            }
            b"pHYs" if op.swaps_sides() && c.data.len() == 9 => {
                // Pixels per unit across and down swap too.
                let mut d = c.data.to_vec();
                d[0..4].copy_from_slice(&c.data[4..8]);
                d[4..8].copy_from_slice(&c.data[0..4]);
                put_chunk(&mut out, b"pHYs", &d);
            }
            // Uncompressed XMP.
            b"iTXt" if c.data.starts_with(b"XML:com.adobe.xmp\0\0") => {
                let mut d = c.data.to_vec();
                set_xmp_orientation(&mut d, 1);
                put_chunk(&mut out, b"iTXt", &d);
            }
            _ => out.extend(c.raw),
        }
    }
    Ok((Some(out), How::Pixels))
}

// --- WebP ----------------------------------------------------------------------------------

/// A RIFF chunk: its kind and data.
type RiffChunk<'a> = ([u8; 4], &'a [u8]);

fn riff_chunks(d: &[u8]) -> Result<Vec<RiffChunk<'_>>, Error> {
    let bad = || Error::Picture(t!("turn.damaged", format = "WebP"));
    if d.get(0..4) != Some(b"RIFF") || d.get(8..12) != Some(b"WEBP") {
        return Err(bad());
    }
    let end = 8 + u32_at(d, 4, false).ok_or_else(bad)? as usize;
    let d = &d[..d.len().min(end)]; // more may follow
    let mut out = vec![];
    let mut i = 12;
    while i + 8 <= d.len() {
        let kind: [u8; 4] = d[i..i + 4].try_into().unwrap();
        let len = u32_at(d, i + 4, false).ok_or_else(bad)? as usize;
        let data = d.get(i + 8..i + 8 + len).ok_or_else(bad)?;
        out.push((kind, data));
        i += 8 + len + (len & 1);
    }
    Ok(out)
}

fn riff(chunks: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut body = b"WEBP".to_vec();
    for (kind, data) in chunks {
        body.extend(kind);
        body.extend((data.len() as u32).to_le_bytes());
        body.extend(data);
        if data.len() & 1 == 1 {
            body.push(0);
        }
    }
    let mut out = b"RIFF".to_vec();
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

/// WebP's EXIF chunk holds TIFF data, some writers with JPEG's "Exif\0\0" first.
fn webp_tiff(exif: &mut [u8]) -> &mut [u8] {
    if exif.starts_with(b"Exif\0\0") { &mut exif[6..] } else { exif }
}

fn webp(data: &[u8], quarters: u32) -> Result<(Option<Vec<u8>>, How), Error> {
    let chunks = riff_chunks(data)?;
    if chunks.iter().any(|(k, _)| k == b"ANIM" || k == b"ANMF") {
        return Err(Error::Animated);
    }
    let mut chunks: Vec<([u8; 4], Vec<u8>)> = chunks.into_iter().map(|(k, d)| (k, d.to_vec())).collect();
    let shown = chunks.iter_mut().find(|(k, _)| k == b"EXIF").and_then(|(_, d)| orientation(webp_tiff(d)));
    let op = Op::from_exif(shown.unwrap_or(1)).then_turn(quarters);
    if op == Op::NONE && shown.is_none_or(|v| v == 1) {
        return Ok((None, How::Pixels));
    }

    if chunks.iter().any(|(k, _)| k == b"VP8L") {
        // Lossless: decoded and saved again, exactly.
        let img = image::load_from_memory_with_format(data, ImageFormat::WebP).map_err(picture_err)?;
        let img = op.apply(img);
        let (img, color) = if img.color().has_alpha() {
            (DynamicImage::ImageRgba8(img.into_rgba8()), image::ExtendedColorType::Rgba8)
        } else {
            (DynamicImage::ImageRgb8(img.into_rgb8()), image::ExtendedColorType::Rgb8)
        };
        let mut fresh = vec![];
        image::codecs::webp::WebPEncoder::new_lossless(&mut fresh)
            .encode(img.as_bytes(), img.width(), img.height(), color)
            .map_err(picture_err)?;
        let vp8l = riff_chunks(&fresh)?
            .into_iter()
            .find(|(k, _)| k == b"VP8L")
            .map(|(_, d)| d.to_vec())
            .ok_or_else(|| picture_err(t!("turn.no_data")))?;
        for (kind, d) in chunks.iter_mut() {
            match &*kind {
                b"VP8L" => *d = vp8l.clone(),
                b"VP8X" if d.len() >= 10 => {
                    d[4..7].copy_from_slice(&(img.width() - 1).to_le_bytes()[..3]);
                    d[7..10].copy_from_slice(&(img.height() - 1).to_le_bytes()[..3]);
                }
                b"EXIF" => {
                    let t = webp_tiff(d);
                    set_orientation(t, 1);
                    drop_exif_thumbnail(t);
                }
                b"XMP " => set_xmp_orientation(d, 1),
                _ => {}
            }
        }
        return Ok((Some(riff(&chunks)), How::Pixels));
    }

    // Lossy: the tag only.
    let v = op.to_exif();
    match chunks.iter_mut().find(|(k, _)| k == b"EXIF") {
        Some((_, d)) => {
            if !set_orientation(webp_tiff(d), v) {
                return Err(Error::NoTag);
            }
        }
        None => {
            if !chunks.iter().any(|(k, _)| k == b"VP8X") {
                // The simple format: an extended header first, which can say there is EXIF.
                let vp8 = &chunks
                    .iter()
                    .find(|(k, _)| k == b"VP8 ")
                    .ok_or_else(|| picture_err(t!("turn.no_data")))?
                    .1;
                let (w, h) = match (u16_at(vp8, 6, false), u16_at(vp8, 8, false)) {
                    (Some(w), Some(h)) => ((w & 0x3FFF) as u32, (h & 0x3FFF) as u32),
                    _ => return Err(picture_err(t!("turn.no_data"))),
                };
                let mut x = vec![0u8; 10];
                x[4..7].copy_from_slice(&(w - 1).to_le_bytes()[..3]);
                x[7..10].copy_from_slice(&(h - 1).to_le_bytes()[..3]);
                chunks.insert(0, (*b"VP8X", x));
            }
            chunks.push((*b"EXIF", exif_with_orientation(v)));
        }
    }
    for (kind, d) in chunks.iter_mut() {
        match &*kind {
            b"VP8X" => d[0] |= 0x08, // "has EXIF"
            b"XMP " => set_xmp_orientation(d, v),
            _ => {}
        }
    }
    Ok((Some(riff(&chunks)), How::Tag))
}

// --- BMP and TIFF --------------------------------------------------------------------------

/// The stored pixels, whatever they are, in their new places; the headers, masks, palette and
/// colour profile stay.
fn bmp(data: &[u8], quarters: u32) -> Result<(Option<Vec<u8>>, How), Error> {
    let damaged = || Error::Picture(t!("turn.damaged", format = "BMP"));
    let u32_of = |at| u32_at(data, at, false).ok_or_else(damaged);
    let (start, header) = (u32_of(10)? as usize, u32_of(14)? as usize);
    let bits = u16_at(data, 28, false).ok_or_else(damaged)? as usize;
    // Run lengths (1, 2), JPEG and PNG (4, 5) have no pixels in rows; nor has the OS/2 header the
    // places used here. All are rare.
    if header < 40 || !matches!(u32_of(30)?, 0 | 3 | 6) || !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32) {
        return Err(Error::Unsupported(t!("turn.compressed_bmp")));
    }
    let (w, signed_h) = (u32_of(18)? as i32, u32_of(22)? as i32);
    let (w, h) = (usize::try_from(w).map_err(|_| damaged())?, signed_h.unsigned_abs() as usize);
    let stride = |w: usize| (w * bits).div_ceil(32) * 4;
    let size = stride(w).checked_mul(h).filter(|&s| s > 0).ok_or_else(damaged)?;
    let end = start.checked_add(size).ok_or_else(damaged)?;
    let mut rows = data.get(start..end).ok_or_else(damaged)?.to_vec();

    let op = Op::NONE.then_turn(quarters);
    let (nw, nh) = op.size(w, h);
    // Rows are stored from the bottom up, unless the height is negative.
    let flip = |rows: &mut Vec<u8>, stride: usize| {
        if signed_h > 0 {
            *rows = rows.chunks(stride).rev().flatten().copied().collect();
        }
    };
    flip(&mut rows, stride(w));
    let mut rows = turn_rows(&rows, stride(w), (w, h), bits, op, stride(nw));
    flip(&mut rows, stride(nw));

    let mut out = data[..start].to_vec();
    let mut set = |at: usize, v: u32| out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    set(18, nw as u32);
    set(22, (nh as i32 * signed_h.signum()) as u32);
    if u32_of(34)? != 0 {
        set(34, rows.len() as u32);
    }
    if op.swaps_sides() {
        // Pixels per metre across and down.
        set(38, u32_of(42)?);
        set(42, u32_of(38)?);
    }
    // What lies behind the pixels (a colour profile) moves with their end.
    let moved = |at: u32| (at as usize + rows.len()).saturating_sub(size) as u32;
    if header >= 124 && u32_of(126)? as usize + 14 >= end {
        set(126, moved(u32_of(126)?));
    }
    set(2, (data.len() - size + rows.len()) as u32);
    out.extend(rows);
    out.extend(&data[end..]);
    Ok((Some(out), How::Pixels))
}

/// Every page of the file, each from the way it is shown.
fn tiff(data: &[u8], quarters: u32) -> Result<(Option<Vec<u8>>, How), Error> {
    let mut out = data.to_vec();
    let mut page = tiff_dir(data);
    let mut seen = std::collections::HashSet::new();
    loop {
        let p = page.ok_or(Error::NoTag)?;
        let at = p.orientation_at.ok_or(Error::NoTag)?;
        let be = p.big_endian;
        let shown = u16_at(data, at, be).filter(|v| (1..=8).contains(v)).ok_or(Error::NoTag)?;
        let v = Op::from_exif(shown).then_turn(quarters).to_exif();
        out[at..at + 2].copy_from_slice(&if be { v.to_be_bytes() } else { v.to_le_bytes() });
        let next = u32_at(data, p.next_link_at, be).unwrap_or(0) as usize;
        if next == 0 || !seen.insert(next) {
            return Ok((Some(out), How::Tag));
        }
        page = tiff_dir_at(data, next, be);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{TempDir, turned};
    use image::{Rgb, RgbImage, Rgba, RgbaImage};
    use std::path::PathBuf;

    /// A picture whose pixels all differ, so any wrong turn shows.
    fn pattern(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 7) as u8, (y * 13) as u8, (x * y) as u8, 255 - x as u8]))
    }

    /// The picture as Apertiph shows it (its orientation applied).
    fn shown(path: &Path) -> RgbaImage {
        crate::decode::decode(path).unwrap().frames.remove(0).image
    }

    /// Renamed while it is being turned: the turned picture, under its new name only.
    #[test]
    fn a_picture_renamed_while_it_is_turned_is_there_once() {
        let d = TempDir::new("turn-rename");
        let (a, b) = (d.path().join("a.png"), d.path().join("b.png"));
        RgbaImage::from_fn(1500, 1000, |x, y| Rgba([(x * y) as u8, (x ^ y) as u8, x as u8, 255]))
            .save(&a)
            .unwrap();
        let turning = std::thread::spawn({
            let a = a.clone();
            move || turn_file(&a, 1).map(drop)
        });
        std::thread::sleep(std::time::Duration::from_millis(30)); // it has been read
        assert!(crate::fsx::move_file(&a, &b).is_ok());
        // (Unless it was renamed before it was read: then it isn't turned, and still there once.)
        let turned = turning.join().unwrap().is_ok();
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
        assert_eq!(image::image_dimensions(&b).unwrap() == (1000, 1500), turned);
    }

    #[test]
    fn ops_match_exif_and_place() {
        let img = DynamicImage::ImageRgba8(pattern(3, 2));
        for v in 1..=8u16 {
            let o = Op::from_exif(v);
            assert_eq!(o.to_exif(), v);
            let mut want = img.clone();
            want.apply_orientation(image::metadata::Orientation::from_exif(v as u8).unwrap());
            assert_eq!(o.apply(img.clone()), want, "orientation {v}");
            for q in 0..4 {
                let op = o.then_turn(q);
                let raw = transform_raw(img.as_bytes(), 3, 2, 4, op);
                assert_eq!(raw, op.apply(img.clone()).as_bytes(), "orientation {v}, {q} turns");
            }
        }
    }

    /// The same picture, but for JPEG's small differences in decoding.
    fn assert_close(a: &RgbaImage, b: &RgbaImage) {
        assert_eq!(a.dimensions(), b.dimensions());
        let diff: u64 = a.as_raw().iter().zip(b.as_raw()).map(|(x, y)| x.abs_diff(*y) as u64).sum();
        let mean = diff / a.as_raw().len() as u64;
        assert!(mean < 3, "mean difference {mean}");
    }

    fn jpeg_file(dir: &TempDir, name: &str, w: u32, h: u32, exif_orientation: Option<u16>) -> PathBuf {
        let rgb = DynamicImage::ImageRgba8(pattern(w, h)).into_rgb8();
        let mut jpg = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 90).encode_image(&rgb).unwrap();
        if let Some(v) = exif_orientation {
            let mut app1 = b"Exif\0\0".to_vec();
            app1.extend(exif_with_orientation(v));
            let mut seg = vec![0xFF, 0xE1];
            seg.extend(((app1.len() + 2) as u16).to_be_bytes());
            seg.extend(app1);
            jpg.splice(2..2, seg);
        }
        let p = dir.path().join(name);
        fs::write(&p, jpg).unwrap();
        p
    }

    fn jpeg_orientation(p: &Path) -> Option<u16> {
        let d = fs::read(p).unwrap();
        jpeg_segments(&d)
            .into_iter()
            .find(|(m, r)| *m == 0xE1 && d[r.clone()].starts_with(b"Exif\0\0"))
            .and_then(|(_, r)| orientation(&d[r.start + 6..r.end]))
    }

    #[test]
    fn jpeg_turns_without_loss() {
        let d = TempDir::new("turn-jpeg");
        let p = jpeg_file(&d, "a.jpg", 64, 48, None);
        let before = shown(&p);
        assert_eq!(turn_file(&p, 1).unwrap(), How::Pixels);
        let once = shown(&p);
        assert_eq!(once.dimensions(), (48, 64));
        // Close to the picture turned (JPEG's own decoding differs a little at the edges)...
        assert_close(&once, &turned(&before, 1));
        // ...and four turns give back the very same pixels.
        for _ in 0..3 {
            turn_file(&p, 1).unwrap();
        }
        assert_eq!(shown(&p), before);
    }

    #[test]
    fn jpeg_counts_the_camera_orientation() {
        let d = TempDir::new("turn-jpeg-exif");
        let p = jpeg_file(&d, "a.jpg", 64, 48, Some(6));
        let before = shown(&p);
        assert_eq!(before.dimensions(), (48, 64));
        turn_file(&p, 3).unwrap(); // back to the way it was stored
        assert_eq!(jpeg_orientation(&p), Some(1));
        assert_eq!(shown(&p).dimensions(), (64, 48));
        turn_file(&p, 1).unwrap();
        assert_eq!(jpeg_orientation(&p), Some(1));
        assert_close(&shown(&p), &before);
    }

    #[test]
    fn jpeg_odd_size_is_trimmed() {
        let d = TempDir::new("turn-jpeg-trim");
        let p = jpeg_file(&d, "a.jpg", 70, 50, None);
        assert_eq!(turn_file(&p, 1).unwrap(), How::Trimmed { left: 2, top: 0 });
        assert_eq!(shown(&p).dimensions(), (48, 70));
        // Whatever the camera's orientation, the strip is gone where `How::Trimmed` says.
        for v in 1..=8 {
            for q in 1..4 {
                let p = jpeg_file(&d, &format!("{v}-{q}.jpg"), 70, 50, Some(v));
                let whole = turned(&shown(&p), q);
                let (left, top) = match turn_file(&p, q).unwrap() {
                    How::Trimmed { left, top } => (left, top),
                    _ => (0, 0),
                };
                let (w, h) = (whole.width() - left, whole.height() - top);
                assert_close(&shown(&p), &image::imageops::crop_imm(&whole, left, top, w, h).to_image());
            }
        }
    }

    #[test]
    fn jpeg_with_a_video_is_left_alone() {
        let d = TempDir::new("turn-jpeg-motion");
        let p = jpeg_file(&d, "a.jpg", 64, 48, None);
        let mut data = fs::read(&p).unwrap();
        data.extend(b"\0\0\0\x18ftypmp42 a video");
        fs::write(&p, &data).unwrap();
        assert!(matches!(turn_file(&p, 1), Err(Error::Extra)));
        assert_eq!(fs::read(&p).unwrap(), data);
    }

    #[test]
    fn png_keeps_depth_palette_and_chunks() {
        let d = TempDir::new("turn-png");
        // 16-bit RGBA with a text chunk.
        let p = d.path().join("deep.png");
        {
            let mut out = vec![];
            let mut enc = png::Encoder::new(&mut out, 5, 3);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Sixteen);
            enc.add_text_chunk("Comment".into(), "kept".into()).unwrap();
            let mut w = enc.write_header().unwrap();
            let px: Vec<u8> = (0..5 * 3 * 8).map(|i| (i * 37 % 251) as u8).collect();
            w.write_image_data(&px).unwrap();
            w.finish().unwrap();
            fs::write(&p, out).unwrap();
        }
        let before = image::open(&p).unwrap();
        turn_file(&p, 1).unwrap();
        let after = image::open(&p).unwrap();
        assert_eq!(after.color(), before.color());
        assert_eq!(after, before.rotate90());
        assert!(fs::read(&p).unwrap().windows(4).any(|w| w == b"kept"));

        // 2-bit palette, an odd width.
        let p = d.path().join("indexed.png");
        let px: Vec<u8> = (0..7 * 3).map(|i| (i % 4) as u8).collect();
        {
            let mut out = vec![];
            let mut enc = png::Encoder::new(&mut out, 7, 3);
            enc.set_color(png::ColorType::Indexed);
            enc.set_depth(png::BitDepth::Two);
            enc.set_palette(vec![0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255]);
            let mut w = enc.write_header().unwrap();
            let stride = 2; // 7 pixels × 2 bits
            let mut packed = vec![0u8; stride * 3];
            for (i, v) in px.iter().enumerate() {
                let (x, y) = (i % 7, i / 7);
                packed[y * stride + x / 4] |= v << (6 - 2 * (x % 4));
            }
            w.write_image_data(&packed).unwrap();
            w.finish().unwrap();
            fs::write(&p, out).unwrap();
        }
        let before = image::open(&p).unwrap();
        turn_file(&p, 3).unwrap();
        assert_eq!(image::open(&p).unwrap(), before.rotate270());
        let mut dec = png::Decoder::new(Cursor::new(fs::read(&p).unwrap()));
        dec.set_transformations(png::Transformations::IDENTITY);
        let info = dec.read_info().unwrap();
        assert_eq!(
            (info.info().color_type, info.info().bit_depth),
            (png::ColorType::Indexed, png::BitDepth::Two)
        );
    }

    #[test]
    fn webp_lossless_turns_exactly() {
        let d = TempDir::new("turn-webp");
        let p = d.path().join("a.webp");
        let img = pattern(9, 4);
        let mut out = vec![];
        image::codecs::webp::WebPEncoder::new_lossless(&mut out)
            .encode(img.as_raw(), 9, 4, image::ExtendedColorType::Rgba8)
            .unwrap();
        fs::write(&p, out).unwrap();
        assert_eq!(turn_file(&p, 1).unwrap(), How::Pixels);
        assert_eq!(shown(&p), turned(&img, 1));
    }

    #[test]
    fn webp_lossy_gets_a_tag() {
        // Only the container matters here: a VP8 chunk with a frame header saying 30 × 20.
        let mut vp8 = vec![0u8; 10];
        vp8[3..6].copy_from_slice(&[0x9D, 0x01, 0x2A]);
        vp8[6..8].copy_from_slice(&30u16.to_le_bytes());
        vp8[8..10].copy_from_slice(&20u16.to_le_bytes());
        let file = riff(&[(*b"VP8 ", vp8)]);
        let (out, how) = webp(&file, 1).unwrap();
        assert_eq!(how, How::Tag);
        let out = out.unwrap();
        let chunks = riff_chunks(&out).unwrap();
        assert_eq!(chunks[0].0, *b"VP8X");
        assert_eq!(chunks[0].1[0] & 0x08, 0x08);
        assert_eq!(u32::from_le_bytes([chunks[0].1[4], chunks[0].1[5], chunks[0].1[6], 0]), 29);
        let exif = chunks.iter().find(|(k, _)| k == b"EXIF").unwrap().1;
        assert_eq!(orientation(exif), Some(6));
        // Again: from 6, one more to the right.
        let (out, _) = webp(&out, 1).unwrap();
        let chunks = riff_chunks(out.as_ref().unwrap()).unwrap();
        assert_eq!(orientation(chunks.iter().find(|(k, _)| k == b"EXIF").unwrap().1), Some(3));
    }

    #[test]
    fn bmp_turns() {
        let d = TempDir::new("turn-bmp");
        let p = d.path().join("a.bmp");
        let img = RgbImage::from_fn(5, 2, |x, y| Rgb([x as u8 * 40, y as u8 * 90, 7]));
        img.save(&p).unwrap();
        turn_file(&p, 2).unwrap();
        assert_eq!(
            image::open(&p).unwrap().into_rgb8(),
            DynamicImage::ImageRgb8(img).rotate180().into_rgb8()
        );
    }

    /// BMPs of every depth keep their palette, resolution, colour profile and size.
    #[test]
    fn bmp_keeps_its_other_data() {
        let d = TempDir::new("turn-bmp-data");
        let p = d.path().join("a.bmp");
        for (bits, w, top_down) in [
            (1, 13, false),
            (4, 5, false),
            (8, 5, true),
            (16, 5, false),
            (24, 5, false),
            (24, 6, true),
            (32, 5, false),
        ] {
            let (h, profile) = (3usize, b"a made-up profile");
            let colours = if bits <= 8 { 1usize << bits } else { 0 };
            let start = 14 + 124 + colours * 4;
            let size = (w * bits as usize).div_ceil(32) * 4 * h;
            let mut f = b"BM".to_vec();
            f.extend(((start + size + profile.len()) as u32).to_le_bytes());
            f.extend([0; 4]);
            for v in [start as u32, 124, w as u32, if top_down { -(h as i32) as u32 } else { h as u32 }] {
                f.extend(v.to_le_bytes());
            }
            f.extend(1u16.to_le_bytes());
            f.extend((bits as u16).to_le_bytes());
            for v in [0, size as u32, 3000, 5000, colours as u32, 0] {
                f.extend(v.to_le_bytes());
            }
            f.resize(14 + 124, 0);
            f[126..130].copy_from_slice(&((start + size - 14) as u32).to_le_bytes());
            f[130..134].copy_from_slice(&(profile.len() as u32).to_le_bytes());
            f.extend((0..colours).flat_map(|i| [(i * 37) as u8, (i * 91) as u8, (i * 151) as u8, 0]));
            f.extend((0..size).map(|i| (i * 73 + i / 3) as u8));
            f.extend(profile);
            // The unused ends of rows are 0, as Apertiph writes them.
            let used = w * bits as usize;
            for row in f[start..start + size].chunks_mut(size / h) {
                for bit in used..row.len() * 8 {
                    row[bit / 8] &= !(0x80 >> (bit % 8));
                }
            }
            std::fs::write(&p, &f).unwrap();
            let before = shown(&p);
            turn_file(&p, 1).unwrap();
            let name = format!("{bits} bits, top down: {top_down}");
            assert_eq!(shown(&p), turned(&before, 1), "{name}");
            let now = std::fs::read(&p).unwrap();
            assert_eq!(u32_at(&now, 38, false), Some(5000), "{name}");
            assert_eq!(u32_at(&now, 2, false), Some(now.len() as u32), "{name}");
            assert_eq!(now[138..start], f[138..start], "{name}");
            assert_eq!(&now[u32_at(&now, 126, false).unwrap() as usize + 14..], profile, "{name}");
            turn_file(&p, 3).unwrap();
            assert_eq!(std::fs::read(&p).unwrap(), f, "{name}: there and back");
        }
        // Compressed: refused, not changed into something else.
        let mut rle = std::fs::read(&p).unwrap();
        rle[30] = 1;
        std::fs::write(&p, &rle).unwrap();
        assert!(matches!(turn_file(&p, 1), Err(Error::Unsupported(_) | Error::Picture(_))));
        assert_eq!(std::fs::read(&p).unwrap(), rle);
    }

    #[test]
    fn every_page_of_a_tiff_turns() {
        // Two pages with only an orientation, 6 and 1.
        let mut f = exif_with_orientation(6);
        let second = f.len() as u32;
        f.extend(&exif_with_orientation(1)[8..]);
        let link = second as usize - 4;
        f[link..link + 4].copy_from_slice(&second.to_le_bytes());
        let (out, how) = tiff(&f, 1).unwrap();
        let out = out.unwrap();
        assert_eq!(how, How::Tag);
        assert_eq!(orientation(&out), Some(3));
        let page = tiff_dir_at(&out, second as usize, false).unwrap();
        assert_eq!(u16_at(&out, page.orientation_at.unwrap(), false), Some(6));
        // One without the tag: none is turned.
        let mut g = f.clone();
        g[second as usize + 2] = 0x13;
        assert!(matches!(tiff(&g, 1), Err(Error::NoTag)));
        // Pages that link in a circle.
        let end = f.len() - 4;
        f[end..].copy_from_slice(&second.to_le_bytes());
        assert!(tiff(&f, 1).is_ok());
    }

    #[test]
    fn what_follows_the_picture_is_kept() {
        let d = TempDir::new("turn-after");
        let img = pattern(16, 32);
        for name in ["a.png", "a.jpg", "a.webp"] {
            let p = d.path().join(name);
            DynamicImage::ImageRgba8(img.clone()).into_rgb8().save(&p).unwrap();
            let mut f = fs::read(&p).unwrap();
            f.extend(b"another program's notes");
            fs::write(&p, &f).unwrap();
            turn_file(&p, 1).unwrap();
            let now = fs::read(&p).unwrap();
            assert!(now.ends_with(b"another program's notes"), "{name}");
            assert_eq!(now.windows(9).filter(|w| w == b"program's").count(), 1, "{name}");
            assert_eq!(shown(&p).dimensions(), (32, 16), "{name}");
        }
    }

    #[test]
    fn xmp_orientation_is_set() {
        let mut x =
            br#"<x tiff:Orientation="6"/><tiff:Orientation>8</tiff:Orientation> tiff:Orientation="12""#
                .to_vec();
        set_xmp_orientation(&mut x, 1);
        assert_eq!(
            x,
            br#"<x tiff:Orientation="1"/><tiff:Orientation>1</tiff:Orientation> tiff:Orientation="12""#
                .to_vec()
        );
    }

    /// Cut-off EXIF data: no orientation, and nothing written past its end.
    #[test]
    fn truncated_exif_is_left_alone() {
        let whole = exif_with_orientation(6);
        for len in 0..whole.len() {
            let mut cut = whole[..len].to_vec();
            assert_eq!(orientation(&cut), None, "{len} bytes");
            assert!(!set_orientation(&mut cut, 1), "{len} bytes");
            drop_exif_thumbnail(&mut cut);
        }
        assert_eq!(orientation(&whole), Some(6));
    }

    #[test]
    fn others_are_refused() {
        let d = TempDir::new("turn-gif");
        let p = d.path().join("a.gif");
        RgbaImage::from_pixel(2, 2, Rgba([1, 2, 3, 255])).save(&p).unwrap();
        assert!(!can_turn(&p));
        assert!(matches!(turn_file(&p, 1), Err(Error::Unsupported(f)) if f == "GIF"));
    }
}
