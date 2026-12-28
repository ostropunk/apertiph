//! Edits as an SVG drawing, which any SVG program can open: the picture (`<image id="picture">`,
//! linked, not embedded), then the items, each with its kind as `class`; the crop is the
//! drawing's `viewBox`.
//!
//! An item another program changed into something Apertiph wouldn't write itself is kept word for word
//! (`Item::Other`): it shows, but isn't Apertiph's to edit. Only what hides something is never taken
//! that way (`Error::HiddenChanged`).

use quick_xml::Reader;
use quick_xml::escape::{escape, unescape};
use quick_xml::events::{BytesStart, Event};

use super::{Area, Colour, Cover, Edits, Error, Item, LEAST_BLUR, Outline, Pen, Point, Rect};

const SVG_NS: &str = "http://www.w3.org/2000/svg";
/// The `id` of the picture itself.
const PICTURE: &str = "picture";
/// How many elements may lie inside one another: each takes some of the stack when it is written or
/// removed. Apertiph writes three, and one more around another program's item each time it is turned.
const MOST_NESTED: usize = 1000;
/// From one line of text to the next, in font sizes.
const LINE_HEIGHT: f64 = 1.2;

#[derive(Debug, Default, PartialEq)]
struct Element {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Element>,
    text: String,
}

impl Element {
    fn new(name: &str) -> Element {
        Element { name: name.into(), ..Default::default() }
    }

    fn attr(mut self, key: &str, value: impl ToString) -> Element {
        self.attrs.push((key.into(), value.to_string()));
        self
    }

    fn place(self, r: &Rect) -> Element {
        self.attr("x", n(r.x)).attr("y", n(r.y)).attr("width", n(r.w)).attr("height", n(r.h))
    }

    fn pen(self, pen: &Pen) -> Element {
        self.attr("fill", "none")
            .attr("stroke", hex(pen.colour))
            .attr("stroke-width", n(pen.width))
            .attr("stroke-linecap", "round")
            .attr("stroke-linejoin", "round")
    }

    fn child(mut self, child: Element) -> Element {
        self.children.push(child);
        self
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    fn number(&self, key: &str) -> Option<f64> {
        number(self.get(key)?)
    }

    fn write(&self, out: &mut String) {
        self.write_start(out);
        if self.children.is_empty() && self.text.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        out.push_str(&escape(&self.text));
        self.children.iter().for_each(|c| c.write(out));
        out.push_str(&format!("</{}>", self.name));
    }

    /// Its start tag, still open.
    fn write_start(&self, out: &mut String) {
        out.push_str(&format!("<{}", self.name));
        for (k, v) in &self.attrs {
            out.push_str(&format!(" {k}=\"{}\"", escape(v)));
        }
    }

    fn is_picture(&self) -> bool {
        self.name == "image" && self.get("id") == Some(PICTURE)
    }

    /// Without what may differ while it says the same: the order of attributes, names (`id`, and
    /// the `filter` that goes by one) and white space between elements.
    fn normal(&self) -> Element {
        let mut attrs = self.attrs.clone();
        attrs.retain(|(k, _)| k != "id" && k != "filter");
        attrs.sort();
        let text = if self.name == "tspan" { &self.text } else { self.text.trim() };
        Element {
            name: self.name.clone(),
            attrs,
            children: self.children.iter().map(Element::normal).collect(),
            text: text.to_string(),
        }
    }

    /// Whether anything in it hides a part of the picture, or shows the picture again.
    fn uses_picture(&self) -> bool {
        self.get("class").is_some_and(|c| c.split_whitespace().any(|c| c == "hide"))
            || self.attrs.iter().any(|(_, v)| v.contains("#picture"))
            || self.children.iter().any(Element::uses_picture)
    }
}

fn number(s: &str) -> Option<f64> {
    s.trim().parse().ok().filter(|v: &f64| v.is_finite())
}

/// Two decimals are plenty for pixels.
fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0 + 0.0 // never "-0"
}

fn n(v: f64) -> String {
    round(v).to_string()
}

fn rounded(p: Point) -> Point {
    Point::new(round(p.x), round(p.y))
}

fn hex(Colour([r, g, b]): Colour) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn colour(s: &str) -> Option<Colour> {
    let v = s.strip_prefix('#').filter(|v| v.len() == 6)?;
    let [_, r, g, b] = u32::from_str_radix(v, 16).ok()?.to_be_bytes();
    Some(Colour([r, g, b]))
}

fn xy(p: Point) -> String {
    format!("{} {}", n(p.x), n(p.y))
}

/// Numbers with spaces or commas between them.
fn numbers(s: &str) -> Option<Vec<f64>> {
    s.split([' ', ',', '\n', '\t']).filter(|s| !s.is_empty()).map(number).collect()
}

// --- writing -------------------------------------------------------------------------------

impl Edits {
    /// The whole drawing. `picture`: the link to the picture's file (none in the library, whose
    /// record knows it).
    pub fn to_svg(&self, picture: Option<&str>) -> String {
        let (w, h) = self.size;
        let mut image = Element::new("image").attr("id", PICTURE).attr("width", w).attr("height", h);
        if let Some(link) = picture {
            image = image.attr("href", link);
        }
        self.document(Some(image), self.items.iter())
    }

    /// Only what is drawn on top of the picture: neither the picture nor what is hidden in it.
    /// None if that is nothing.
    pub(super) fn overlay(&self) -> Option<String> {
        let mut items = self.items.iter().filter(|i| !matches!(i, Item::Hide { .. })).peekable();
        items.peek()?;
        Some(self.document(None, items))
    }

    fn document<'a>(&self, image: Option<Element>, items: impl Iterator<Item = &'a Item>) -> String {
        let Area { x, y, w, h } = self.shown();
        let mut root = Element::new("svg")
            .attr("xmlns", SVG_NS)
            .attr("width", w)
            .attr("height", h)
            .attr("viewBox", format!("{x} {y} {w} {h}"));
        root.attrs.extend(self.extra.iter().cloned());
        let mut out = String::new();
        root.write_start(&mut out);
        out.push_str(">\n");
        if let Some(image) = image {
            image.write(&mut out);
            out.push('\n');
        }
        for (i, item) in items.enumerate() {
            match item {
                Item::Other(raw) => out.push_str(raw),
                _ => element(item, i).write(&mut out),
            }
            out.push('\n');
        }
        out.push_str("</svg>\n");
        out
    }
}

/// An item as Apertiph writes it. `nr`: its place in the drawing, for a name of its own.
fn element(item: &Item, nr: usize) -> Element {
    match item {
        Item::Hide { area, cover: Cover::Solid(c) } => {
            Element::new("rect").attr("class", "hide").place(area).attr("fill", hex(*c))
        }
        // A window onto the picture itself, blurred: an inner drawing cuts off at its edges.
        Item::Hide { area, cover: Cover::Blur(by) } => {
            let id = format!("blur-{nr}");
            let blur = Element::new("feGaussianBlur").attr("stdDeviation", n(*by));
            let filter = Element::new("filter").attr("id", &id).attr("color-interpolation-filters", "sRGB");
            let view = format!("{} {} {} {}", n(area.x), n(area.y), n(area.w), n(area.h));
            Element::new("svg")
                .attr("class", "hide")
                .place(area)
                .attr("viewBox", view)
                .child(filter.child(blur))
                .child(Element::new("use").attr("href", "#picture").attr("filter", format!("url(#{id})")))
        }
        Item::Text { at, text, size, colour, turns } => {
            // Rounded first: what is worked out from them comes out the same when read again.
            let (at, size) = (rounded(*at), round(*size));
            let mut e = Element::new("text")
                .attr("class", "text")
                .attr("x", n(at.x))
                .attr("y", n(at.y))
                .attr("font-family", "sans-serif")
                .attr("font-weight", "bold")
                .attr("font-size", n(size))
                .attr("fill", hex(*colour))
                .attr("stroke", hex(colour.outline()))
                .attr("stroke-width", n(size * 0.15))
                .attr("stroke-linejoin", "round")
                .attr("paint-order", "stroke")
                .attr("xml:space", "preserve");
            if turns % 4 != 0 {
                e = e.attr("transform", format!("rotate({} {})", turns % 4 * 90, xy(at)));
            }
            for (i, line) in text.split('\n').enumerate() {
                let y = at.y + i as f64 * size * LINE_HEIGHT;
                let mut span = Element::new("tspan").attr("x", n(at.x)).attr("y", n(y));
                // Control characters can't be in XML at all.
                span.text = line.chars().filter(|c| !c.is_control()).collect();
                e = e.child(span);
            }
            e
        }
        Item::Draw { points, pen } => {
            // A single point twice: a line of no length, which round ends make a dot.
            let dot = if points.len() == 1 { &points[..] } else { &[] };
            let points: Vec<String> = points.iter().chain(dot).map(|p| xy(*p)).collect();
            Element::new("polyline").attr("class", "draw").attr("points", points.join(" ")).pen(pen)
        }
        Item::Arrow { from, to, pen } => {
            let (from, to) = (rounded(*from), rounded(*to));
            let along = (to.y - from.y).atan2(to.x - from.x);
            let head = (round(pen.width) * 5.0).min((to.x - from.x).hypot(to.y - from.y));
            let side = |turn: f64| {
                let (sin, cos) = (along + turn).sin_cos();
                xy(Point::new(to.x - head * cos, to.y - head * sin))
            };
            let (left, right, from, to) = (side(0.5), side(-0.5), xy(from), xy(to));
            let d = format!("M {from} L {to} M {left} L {to} L {right}");
            Element::new("path").attr("class", "arrow").attr("d", d).pen(pen)
        }
        Item::Shape { outline, pen } => {
            let shape = |name| Element::new(name).attr("class", "shape");
            match outline {
                Outline::Box(r) => shape("rect").place(r),
                Outline::Ellipse(r) => {
                    let (rx, ry) = (r.w / 2.0, r.h / 2.0);
                    shape("ellipse")
                        .attr("cx", n(r.x + rx))
                        .attr("cy", n(r.y + ry))
                        .attr("rx", n(rx))
                        .attr("ry", n(ry))
                }
                Outline::Line(a, b) => {
                    shape("line").attr("x1", n(a.x)).attr("y1", n(a.y)).attr("x2", n(b.x)).attr("y2", n(b.y))
                }
            }
            .pen(pen)
        }
        Item::Other(_) => unreachable!("written as it is"),
    }
}

// --- reading -------------------------------------------------------------------------------

fn unreadable(e: impl std::fmt::Display) -> Error {
    Error::Unreadable(e.to_string())
}

impl Edits {
    pub fn from_svg(svg: &str) -> Result<Edits, Error> {
        let (root, parts) = parse(svg)?;
        let picture = parts.iter().filter_map(|(_, e)| e.as_ref()).find(|e| e.is_picture());
        let size = picture
            .filter(|p| p.get("transform").is_none())
            .filter(|p| ["x", "y"].iter().all(|k| p.get(k).is_none_or(|v| number(v) == Some(0.0))))
            .and_then(|p| Some((p.number("width")?, p.number("height")?)))
            .filter(|(w, h)| [w, h].iter().all(|v| (1.0..=f64::from(u32::MAX)).contains(*v)))
            .ok_or_else(|| unreadable(t!("edits.no_picture")))?;
        let mut edits = Edits::new((size.0 as u32, size.1 as u32));
        // Without one it isn't known what was cropped away.
        let shown = root.get("viewBox").and_then(numbers).filter(|v| v.len() == 4);
        let area = shown
            .map(|v| Rect { x: v[0].round(), y: v[1].round(), w: v[2].round(), h: v[3].round() })
            .and_then(|r| r.pixels(edits.size))
            .ok_or_else(|| unreadable("viewBox"))?;
        edits.crop = (area != edits.shown()).then_some(area);
        let ours = ["xmlns", "width", "height", "viewBox"];
        edits.extra = root.attrs.into_iter().filter(|(k, _)| !ours.contains(&k.as_str())).collect();
        for (raw, e) in &parts {
            let e = e.as_ref();
            if e.is_some_and(Element::is_picture) {
                continue;
            }
            let ours = e.and_then(|e| item(e).filter(|i| element(i, 0).normal() == e.normal()));
            let hides = ours.as_ref().is_none_or(|i| !matches!(i, Item::Hide { .. }) || hides_something(i));
            if !hides || ours.is_none() && e.is_some_and(Element::uses_picture) {
                return Err(Error::HiddenChanged);
            }
            edits.items.push(ours.unwrap_or_else(|| Item::Other(raw.to_string())));
        }
        Ok(edits)
    }
}

/// Apertiph makes no cover without a size (one below 0 isn't drawn by other programs), and no blur that
/// what is under it can be read through.
fn hides_something(item: &Item) -> bool {
    let Item::Hide { area, cover } = item else { return false };
    let covers = match cover {
        Cover::Solid(_) => true,
        Cover::Blur(by) => *by >= LEAST_BLUR,
    };
    covers && area.w > 0.0 && area.h > 0.0
}

/// A thing in the drawing: its text as it stands there, and what that says (None for a comment).
type Part<'a> = (&'a str, Option<Element>);

/// The drawing's own element (without what is in it), and each thing in it.
fn parse(svg: &str) -> Result<(Element, Vec<Part<'_>>), Error> {
    let mut reader = Reader::from_str(svg);
    let mut open: Vec<Element> = vec![]; // the elements around the reader's position
    let mut parts = vec![];
    let mut part_start = 0;
    loop {
        let before = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(unreadable)?;
        let after = reader.buffer_position() as usize;
        if open.len() == 1 {
            part_start = before;
        }
        let closed = match event {
            Event::Start(e) => {
                if open.len() == MOST_NESTED {
                    return Err(unreadable(t!("edits.too_nested")));
                }
                open.push(start(&e)?);
                continue;
            }
            Event::Empty(e) => start(&e)?,
            Event::End(_) => open.pop().ok_or_else(|| unreadable("</>"))?,
            Event::Text(t) => {
                add_text(&mut open, &t.decode().map_err(unreadable)?);
                continue;
            }
            Event::CData(t) => {
                add_text(&mut open, &t.decode().map_err(unreadable)?);
                continue;
            }
            Event::GeneralRef(_) => {
                add_text(&mut open, &unescape(&svg[before..after]).map_err(unreadable)?);
                continue;
            }
            Event::Comment(_) => {
                if open.len() == 1 {
                    parts.push((&svg[before..after], None));
                }
                continue;
            }
            Event::Eof => return Err(unreadable(t!("edits.no_picture"))),
            _ => continue,
        };
        match open.len() {
            0 if closed.name == "svg" => return Ok((closed, parts)),
            0 => return Err(unreadable(format!("<{}>", closed.name))),
            1 => parts.push((&svg[part_start..after], Some(closed))),
            _ => open.last_mut().expect("two or more").children.push(closed),
        }
    }
}

fn start(e: &BytesStart) -> Result<Element, Error> {
    let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
    let mut out = Element { name, ..Default::default() };
    for a in e.attributes() {
        let a = a.map_err(unreadable)?;
        let value = a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map_err(unreadable)?.into_owned();
        out.attrs.push((String::from_utf8_lossy(a.key.as_ref()).into_owned(), value));
    }
    Ok(out)
}

fn add_text(open: &mut [Element], text: &str) {
    if let Some(e) = open.last_mut() {
        e.text.push_str(text);
    }
}

/// What the element would be if Apertiph wrote it. The caller checks that it did, by writing it again.
fn item(e: &Element) -> Option<Item> {
    let rect =
        || Some(Rect { x: e.number("x")?, y: e.number("y")?, w: e.number("width")?, h: e.number("height")? });
    let pen = || Some(Pen { colour: colour(e.get("stroke")?)?, width: e.number("stroke-width")? });
    let point = |x: &str, y: &str| Some(Point::new(e.number(x)?, e.number(y)?));
    Some(match (e.get("class")?, e.name.as_str()) {
        ("hide", "rect") => Item::Hide { area: rect()?, cover: Cover::Solid(colour(e.get("fill")?)?) },
        ("hide", "svg") => {
            let blur = e.children.first()?.children.first()?;
            Item::Hide { area: rect()?, cover: Cover::Blur(blur.number("stdDeviation")?) }
        }
        ("text", "text") => Item::Text {
            at: point("x", "y")?,
            text: e.children.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("\n"),
            size: e.number("font-size")?,
            colour: colour(e.get("fill")?)?,
            turns: match e.get("transform") {
                Some(t) => (number(t.strip_prefix("rotate(")?.split(' ').next()?)? / 90.0) as u32,
                None => 0,
            },
        },
        ("draw", "polyline") => {
            let points = numbers(e.get("points")?)?;
            Item::Draw {
                points: points.chunks_exact(2).map(|p| Point::new(p[0], p[1])).collect(),
                pen: pen()?,
            }
        }
        ("arrow", "path") => {
            let mut parts = e.get("d")?.split([' ', 'M', 'L']).filter_map(number);
            let mut next = || Some(Point::new(parts.next()?, parts.next()?));
            Item::Arrow { from: next()?, to: next()?, pen: pen()? }
        }
        ("shape", name) => {
            let outline = match name {
                "rect" => Outline::Box(rect()?),
                "ellipse" => {
                    let (c, r) = (point("cx", "cy")?, point("rx", "ry")?);
                    Outline::Ellipse(Rect { x: c.x - r.x, y: c.y - r.y, w: r.x * 2.0, h: r.y * 2.0 })
                }
                "line" => Outline::Line(point("x1", "y1")?, point("x2", "y2")?),
                _ => return None,
            };
            Item::Shape { outline, pen: pen()? }
        }
        _ => return None,
    })
}
