//! Edits as an SVG drawing, which any SVG program can open: the picture (`<image id="picture">`,
//! linked, not embedded), then the items, each with its kind as `class`; the crop is the
//! drawing's `viewBox`.
//!
//! An item that another program changed into something Apertiph wouldn't write is kept word for word
//! (`Item::ForeignSvg`): it shows, but can't be edited here. The exception is something that hides a part
//! of the picture: if that was changed, the drawing is refused (`Error::HiddenAreaChanged`).

use quick_xml::Reader;
use quick_xml::escape::{escape, unescape};
use quick_xml::events::{BytesStart, Event};

use super::{Colour, Cover, Edits, Error, Item, MIN_BLUR_PX, Outline, Pen, PixelRect, Point, Rect};

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";
/// The `id` of the element that shows the picture.
const PICTURE_ID: &str = "picture";
/// How many elements may lie inside one another: each takes some of the stack when it is written or
/// removed. Apertiph writes three, and one more around another program's item each time it is turned.
const MAX_NESTED_ELEMENTS: usize = 1000;
/// From one line of text to the next, in font sizes.
const LINE_HEIGHT: f64 = 1.2;

#[derive(Debug, Default, PartialEq)]
struct Element {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<Element>,
    text: String,
}

impl Element {
    fn new(name: &str) -> Element {
        Element { name: name.into(), ..Default::default() }
    }

    fn with_attribute(mut self, name: &str, value: impl ToString) -> Element {
        self.attributes.push((name.into(), value.to_string()));
        self
    }

    fn with_rect(self, rect: &Rect) -> Element {
        self.with_attribute("x", number_text(rect.x))
            .with_attribute("y", number_text(rect.y))
            .with_attribute("width", number_text(rect.w))
            .with_attribute("height", number_text(rect.h))
    }

    fn with_pen(self, pen: &Pen) -> Element {
        self.with_attribute("fill", "none")
            .with_attribute("stroke", hex_colour(pen.colour))
            .with_attribute("stroke-width", number_text(pen.width))
            .with_attribute("stroke-linecap", "round")
            .with_attribute("stroke-linejoin", "round")
    }

    fn with_child(mut self, child: Element) -> Element {
        self.children.push(child);
        self
    }

    fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(attribute_name, _)| attribute_name == name)
            .map(|(_, value)| value.as_str())
    }

    fn number_attribute(&self, name: &str) -> Option<f64> {
        parse_number(self.attribute(name)?)
    }

    fn write(&self, svg: &mut String) {
        self.write_start_tag(svg);
        if self.children.is_empty() && self.text.is_empty() {
            svg.push_str("/>");
            return;
        }
        svg.push('>');
        svg.push_str(&escape(&self.text));
        self.children.iter().for_each(|child| child.write(svg));
        svg.push_str(&format!("</{}>", self.name));
    }

    /// Its start tag, still open.
    fn write_start_tag(&self, svg: &mut String) {
        svg.push_str(&format!("<{}", self.name));
        for (name, value) in &self.attributes {
            svg.push_str(&format!(" {name}=\"{}\"", escape(value)));
        }
    }

    fn is_picture(&self) -> bool {
        self.name == "image" && self.attribute("id") == Some(PICTURE_ID)
    }

    /// The element without the differences that mean nothing: the order of the attributes, the names
    /// (`id`, and `filter`, which refers to one) and the white space between elements.
    fn normalized(&self) -> Element {
        let mut attributes = self.attributes.clone();
        attributes.retain(|(name, _)| name != "id" && name != "filter");
        attributes.sort();
        let text = if self.name == "tspan" { &self.text } else { self.text.trim() };
        Element {
            name: self.name.clone(),
            attributes,
            children: self.children.iter().map(Element::normalized).collect(),
            text: text.to_string(),
        }
    }

    /// Whether it, or an element in it, hides a part of the picture or shows the picture once more (as a
    /// blur does).
    fn hides_or_reuses_picture(&self) -> bool {
        self.attribute("class").is_some_and(|classes| classes.split_whitespace().any(|class| class == "hide"))
            || self.attributes.iter().any(|(_, value)| value.contains("#picture"))
            || self.children.iter().any(Element::hides_or_reuses_picture)
    }
}

fn parse_number(text: &str) -> Option<f64> {
    text.trim().parse().ok().filter(|number: &f64| number.is_finite())
}

/// Two decimals are plenty for pixels.
fn round_to_hundredths(value: f64) -> f64 {
    (value * 100.0).round() / 100.0 + 0.0 // never "-0"
}

fn number_text(value: f64) -> String {
    round_to_hundredths(value).to_string()
}

fn rounded_point(point: Point) -> Point {
    Point::new(round_to_hundredths(point.x), round_to_hundredths(point.y))
}

fn hex_colour(Colour([r, g, b]): Colour) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn parse_colour(text: &str) -> Option<Colour> {
    let digits = text.strip_prefix('#').filter(|digits| digits.len() == 6)?;
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some(Colour([r, g, b]))
}

fn point_text(point: Point) -> String {
    format!("{} {}", number_text(point.x), number_text(point.y))
}

/// Numbers with spaces or commas between them.
fn parse_numbers(text: &str) -> Option<Vec<f64>> {
    text.split([' ', ',', '\n', '\t']).filter(|part| !part.is_empty()).map(parse_number).collect()
}

// --- writing -------------------------------------------------------------------------------

impl Edits {
    /// The whole drawing. `picture_link`: the link to the picture's file. The library's drawings have
    /// none: the library knows which picture they belong to.
    pub fn to_svg(&self, picture_link: Option<&str>) -> String {
        let (w, h) = self.picture_size;
        let mut picture_element = Element::new("image")
            .with_attribute("id", PICTURE_ID)
            .with_attribute("width", w)
            .with_attribute("height", h);
        if let Some(link) = picture_link {
            picture_element = picture_element.with_attribute("href", link);
        }
        self.svg_document(Some(picture_element), self.items.iter())
    }

    /// Only the items on top of the picture: without the picture and its hidden areas. None: there
    /// are no such items.
    pub(super) fn overlay_svg(&self) -> Option<String> {
        let mut items = self.items.iter().filter(|item| !matches!(item, Item::HiddenArea { .. })).peekable();
        items.peek()?;
        Some(self.svg_document(None, items))
    }

    fn svg_document<'a>(
        &self,
        picture_element: Option<Element>,
        items: impl Iterator<Item = &'a Item>,
    ) -> String {
        let PixelRect { x, y, w, h } = self.visible_area();
        let mut root = Element::new("svg")
            .with_attribute("xmlns", SVG_NAMESPACE)
            .with_attribute("width", w)
            .with_attribute("height", h)
            .with_attribute("viewBox", format!("{x} {y} {w} {h}"));
        root.attributes.extend(self.foreign_attributes.iter().cloned());
        let mut svg = String::new();
        root.write_start_tag(&mut svg);
        svg.push_str(">\n");
        if let Some(picture_element) = picture_element {
            picture_element.write(&mut svg);
            svg.push('\n');
        }
        for (index, item) in items.enumerate() {
            match item {
                Item::ForeignSvg(foreign_svg) => svg.push_str(foreign_svg),
                _ => item_element(item, index).write(&mut svg),
            }
            svg.push('\n');
        }
        svg.push_str("</svg>\n");
        svg
    }
}

/// An item as Apertiph writes it. `index` is its place in the drawing: a blur's `id` is made from it.
fn item_element(item: &Item, index: usize) -> Element {
    match item {
        Item::HiddenArea { area, cover: Cover::Solid(colour) } => Element::new("rect")
            .with_attribute("class", "hide")
            .with_rect(area)
            .with_attribute("fill", hex_colour(*colour)),
        // The picture shown again, blurred, in an inner `<svg>`, which shows only what is within its
        // edges.
        Item::HiddenArea { area, cover: Cover::Blur(deviation) } => {
            let filter_id = format!("blur-{index}");
            let blur = Element::new("feGaussianBlur").with_attribute("stdDeviation", number_text(*deviation));
            let filter = Element::new("filter")
                .with_attribute("id", &filter_id)
                .with_attribute("color-interpolation-filters", "sRGB");
            let view_box = format!(
                "{} {} {} {}",
                number_text(area.x),
                number_text(area.y),
                number_text(area.w),
                number_text(area.h)
            );
            Element::new("svg")
                .with_attribute("class", "hide")
                .with_rect(area)
                .with_attribute("viewBox", view_box)
                .with_child(filter.with_child(blur))
                .with_child(
                    Element::new("use")
                        .with_attribute("href", "#picture")
                        .with_attribute("filter", format!("url(#{filter_id})")),
                )
        }
        Item::Text { baseline_start, text, font_size, colour, quarter_turns } => {
            // Rounded first, so that what is calculated from them is the same when it is read again.
            let (baseline_start, font_size) =
                (rounded_point(*baseline_start), round_to_hundredths(*font_size));
            let mut text_element = Element::new("text")
                .with_attribute("class", "text")
                .with_attribute("x", number_text(baseline_start.x))
                .with_attribute("y", number_text(baseline_start.y))
                .with_attribute("font-family", "sans-serif")
                .with_attribute("font-weight", "bold")
                .with_attribute("font-size", number_text(font_size))
                .with_attribute("fill", hex_colour(*colour))
                .with_attribute("stroke", hex_colour(colour.contrasting()))
                .with_attribute("stroke-width", number_text(font_size * 0.15))
                .with_attribute("stroke-linejoin", "round")
                .with_attribute("paint-order", "stroke")
                .with_attribute("xml:space", "preserve");
            if quarter_turns % 4 != 0 {
                text_element = text_element.with_attribute(
                    "transform",
                    format!("rotate({} {})", quarter_turns % 4 * 90, point_text(baseline_start)),
                );
            }
            for (i, line) in text.split('\n').enumerate() {
                let y = baseline_start.y + i as f64 * font_size * LINE_HEIGHT;
                let mut span = Element::new("tspan")
                    .with_attribute("x", number_text(baseline_start.x))
                    .with_attribute("y", number_text(y));
                // Control characters can't be in XML at all.
                span.text = line.chars().filter(|character| !character.is_control()).collect();
                text_element = text_element.with_child(span);
            }
            text_element
        }
        Item::Freehand { points, pen } => {
            // A single point is written twice: a line without length, which its round ends make a dot.
            let repeated_point = if points.len() == 1 { &points[..] } else { &[] };
            let points: Vec<String> =
                points.iter().chain(repeated_point).map(|point| point_text(*point)).collect();
            Element::new("polyline")
                .with_attribute("class", "draw")
                .with_attribute("points", points.join(" "))
                .with_pen(pen)
        }
        Item::Arrow { from, to, pen } => {
            let (from, to) = (rounded_point(*from), rounded_point(*to));
            let direction = (to.y - from.y).atan2(to.x - from.x);
            let head_length =
                (round_to_hundredths(pen.width) * 5.0).min((to.x - from.x).hypot(to.y - from.y));
            let head_end = |angle: f64| {
                let (sin, cos) = (direction + angle).sin_cos();
                point_text(Point::new(to.x - head_length * cos, to.y - head_length * sin))
            };
            let (left, right, from, to) = (head_end(0.5), head_end(-0.5), point_text(from), point_text(to));
            let path_data = format!("M {from} L {to} M {left} L {to} L {right}");
            Element::new("path").with_attribute("class", "arrow").with_attribute("d", path_data).with_pen(pen)
        }
        Item::Shape { outline, pen } => {
            let shape_element = |name| Element::new(name).with_attribute("class", "shape");
            match outline {
                Outline::Box(rect) => shape_element("rect").with_rect(rect),
                Outline::Ellipse(rect) => {
                    let (rx, ry) = (rect.w / 2.0, rect.h / 2.0);
                    shape_element("ellipse")
                        .with_attribute("cx", number_text(rect.x + rx))
                        .with_attribute("cy", number_text(rect.y + ry))
                        .with_attribute("rx", number_text(rx))
                        .with_attribute("ry", number_text(ry))
                }
                Outline::Line(start, end) => shape_element("line")
                    .with_attribute("x1", number_text(start.x))
                    .with_attribute("y1", number_text(start.y))
                    .with_attribute("x2", number_text(end.x))
                    .with_attribute("y2", number_text(end.y)),
            }
            .with_pen(pen)
        }
        Item::ForeignSvg(_) => unreachable!("written as it is"),
    }
}

// --- reading -------------------------------------------------------------------------------

fn unreadable_error(error: impl std::fmt::Display) -> Error {
    Error::Unreadable(error.to_string())
}

impl Edits {
    pub fn from_svg(svg: &str) -> Result<Edits, Error> {
        let (root, parts) = parse_svg(svg)?;
        let picture_element =
            parts.iter().filter_map(|(_, element)| element.as_ref()).find(|element| element.is_picture());
        let picture_size = picture_element
            .filter(|element| element.attribute("transform").is_none())
            .filter(|element| {
                ["x", "y"]
                    .iter()
                    .all(|name| element.attribute(name).is_none_or(|value| parse_number(value) == Some(0.0)))
            })
            .and_then(|element| {
                Some((element.number_attribute("width")?, element.number_attribute("height")?))
            })
            .filter(|(w, h)| [w, h].iter().all(|length| (1.0..=f64::from(u32::MAX)).contains(*length)))
            .ok_or_else(|| unreadable_error(t!("edits.no_picture")))?;
        let mut edits = Edits::new((picture_size.0 as u32, picture_size.1 as u32));
        // Without a `viewBox` it isn't known what was cropped away.
        let view_box = root.attribute("viewBox").and_then(parse_numbers).filter(|numbers| numbers.len() == 4);
        let visible_area = view_box
            .map(|view_box| Rect {
                x: view_box[0].round(),
                y: view_box[1].round(),
                w: view_box[2].round(),
                h: view_box[3].round(),
            })
            .and_then(|rect| rect.to_pixel_rect(edits.picture_size))
            .ok_or_else(|| unreadable_error("viewBox"))?;
        edits.crop = (visible_area != edits.visible_area()).then_some(visible_area);
        let own_attributes = ["xmlns", "width", "height", "viewBox"];
        edits.foreign_attributes = root
            .attributes
            .into_iter()
            .filter(|(name, _)| !own_attributes.contains(&name.as_str()))
            .collect();
        for (part_svg, element) in &parts {
            let element = element.as_ref();
            if element.is_some_and(Element::is_picture) {
                continue;
            }
            let own_item = element.and_then(|element| {
                parse_item(element).filter(|item| item_element(item, 0).normalized() == element.normalized())
            });
            let is_cover_effective = own_item
                .as_ref()
                .is_none_or(|item| !matches!(item, Item::HiddenArea { .. }) || hides_something(item));
            if !is_cover_effective
                || own_item.is_none() && element.is_some_and(Element::hides_or_reuses_picture)
            {
                return Err(Error::HiddenAreaChanged);
            }
            edits.items.push(own_item.unwrap_or_else(|| Item::ForeignSvg(part_svg.to_string())));
        }
        Ok(edits)
    }
}

/// Whether a hidden area really hides something. Apertiph makes none without a size (other programs
/// don't draw one with a size below 0), and none with a blur so weak that what is under it can be read.
fn hides_something(item: &Item) -> bool {
    let Item::HiddenArea { area, cover } = item else { return false };
    let is_strong_enough = match cover {
        Cover::Solid(_) => true,
        Cover::Blur(deviation) => *deviation >= MIN_BLUR_PX,
    };
    is_strong_enough && area.w > 0.0 && area.h > 0.0
}

/// An element or a comment directly in the drawing: its SVG word for word, and the element read from
/// it (None: a comment).
type SvgPart<'a> = (&'a str, Option<Element>);

/// The drawing's `<svg>` element (without its children), and each part directly in it.
fn parse_svg(svg: &str) -> Result<(Element, Vec<SvgPart<'_>>), Error> {
    let mut reader = Reader::from_str(svg);
    let mut open_elements: Vec<Element> = vec![]; // the elements around the reader's position
    let mut parts = vec![];
    let mut part_start = 0;
    loop {
        let event_start = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(unreadable_error)?;
        let event_end = reader.buffer_position() as usize;
        if open_elements.len() == 1 {
            part_start = event_start;
        }
        let closed_element = match event {
            Event::Start(tag) => {
                if open_elements.len() == MAX_NESTED_ELEMENTS {
                    return Err(unreadable_error(t!("edits.too_nested")));
                }
                open_elements.push(read_start_tag(&tag)?);
                continue;
            }
            Event::Empty(tag) => read_start_tag(&tag)?,
            Event::End(_) => open_elements.pop().ok_or_else(|| unreadable_error("</>"))?,
            Event::Text(text) => {
                add_text(&mut open_elements, &text.decode().map_err(unreadable_error)?);
                continue;
            }
            Event::CData(text) => {
                add_text(&mut open_elements, &text.decode().map_err(unreadable_error)?);
                continue;
            }
            Event::GeneralRef(_) => {
                add_text(
                    &mut open_elements,
                    &unescape(&svg[event_start..event_end]).map_err(unreadable_error)?,
                );
                continue;
            }
            Event::Comment(_) => {
                if open_elements.len() == 1 {
                    parts.push((&svg[event_start..event_end], None));
                }
                continue;
            }
            Event::Eof => return Err(unreadable_error(t!("edits.no_picture"))),
            _ => continue,
        };
        match open_elements.len() {
            0 if closed_element.name == "svg" => return Ok((closed_element, parts)),
            0 => return Err(unreadable_error(format!("<{}>", closed_element.name))),
            1 => parts.push((&svg[part_start..event_end], Some(closed_element))),
            _ => open_elements.last_mut().expect("two or more").children.push(closed_element),
        }
    }
}

fn read_start_tag(tag: &BytesStart) -> Result<Element, Error> {
    let name = String::from_utf8_lossy(tag.name().as_ref()).into_owned();
    let mut element = Element { name, ..Default::default() };
    for attribute in tag.attributes() {
        let attribute = attribute.map_err(unreadable_error)?;
        let value = attribute
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(unreadable_error)?
            .into_owned();
        element.attributes.push((String::from_utf8_lossy(attribute.key.as_ref()).into_owned(), value));
    }
    Ok(element)
}

fn add_text(open_elements: &mut [Element], text: &str) {
    if let Some(element) = open_elements.last_mut() {
        element.text.push_str(text);
    }
}

/// The item that the element would be if Apertiph wrote it. The caller checks that by writing the item
/// again and comparing.
fn parse_item(element: &Element) -> Option<Item> {
    let read_rect = || {
        Some(Rect {
            x: element.number_attribute("x")?,
            y: element.number_attribute("y")?,
            w: element.number_attribute("width")?,
            h: element.number_attribute("height")?,
        })
    };
    let read_pen = || {
        Some(Pen {
            colour: parse_colour(element.attribute("stroke")?)?,
            width: element.number_attribute("stroke-width")?,
        })
    };
    let read_point =
        |x: &str, y: &str| Some(Point::new(element.number_attribute(x)?, element.number_attribute(y)?));
    Some(match (element.attribute("class")?, element.name.as_str()) {
        ("hide", "rect") => Item::HiddenArea {
            area: read_rect()?,
            cover: Cover::Solid(parse_colour(element.attribute("fill")?)?),
        },
        ("hide", "svg") => {
            let blur = element.children.first()?.children.first()?;
            Item::HiddenArea {
                area: read_rect()?,
                cover: Cover::Blur(blur.number_attribute("stdDeviation")?),
            }
        }
        ("text", "text") => Item::Text {
            baseline_start: read_point("x", "y")?,
            text: element.children.iter().map(|child| child.text.as_str()).collect::<Vec<_>>().join("\n"),
            font_size: element.number_attribute("font-size")?,
            colour: parse_colour(element.attribute("fill")?)?,
            quarter_turns: match element.attribute("transform") {
                Some(transform) => {
                    (parse_number(transform.strip_prefix("rotate(")?.split(' ').next()?)? / 90.0) as u32
                }
                None => 0,
            },
        },
        ("draw", "polyline") => {
            let coordinates = parse_numbers(element.attribute("points")?)?;
            Item::Freehand {
                points: coordinates.chunks_exact(2).map(|pair| Point::new(pair[0], pair[1])).collect(),
                pen: read_pen()?,
            }
        }
        ("arrow", "path") => {
            let mut numbers = element.attribute("d")?.split([' ', 'M', 'L']).filter_map(parse_number);
            let mut next_point = || Some(Point::new(numbers.next()?, numbers.next()?));
            Item::Arrow { from: next_point()?, to: next_point()?, pen: read_pen()? }
        }
        ("shape", element_name) => {
            let outline = match element_name {
                "rect" => Outline::Box(read_rect()?),
                "ellipse" => {
                    let (centre, radii) = (read_point("cx", "cy")?, read_point("rx", "ry")?);
                    Outline::Ellipse(Rect {
                        x: centre.x - radii.x,
                        y: centre.y - radii.y,
                        w: radii.x * 2.0,
                        h: radii.y * 2.0,
                    })
                }
                "line" => Outline::Line(read_point("x1", "y1")?, read_point("x2", "y2")?),
                _ => return None,
            };
            Item::Shape { outline, pen: read_pen()? }
        }
        _ => return None,
    })
}
