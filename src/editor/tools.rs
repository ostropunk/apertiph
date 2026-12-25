//! The edit page's tools, and how what they make looks: the choices in its bar.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Tool {
    Select,
    Text,
    Hide,
    Draw,
    Arrow,
    Shape,
    Crop,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Form {
    Box,
    Ellipse,
    Line,
}

/// A choice's name in the actions, and what it is.
type Named<T> = (&'static str, T);

pub(super) const TOOLS: [Named<Tool>; 7] = [
    ("select", Tool::Select),
    ("text", Tool::Text),
    ("hide", Tool::Hide),
    ("draw", Tool::Draw),
    ("arrow", Tool::Arrow),
    ("shape", Tool::Shape),
    ("crop", Tool::Crop),
];
pub(super) const COVERS: [Named<bool>; 2] = [("blur", false), ("solid", true)];
pub(super) const FORMS: [Named<Form>; 3] =
    [("box", Form::Box), ("ellipse", Form::Ellipse), ("line", Form::Line)];
pub(super) const COLOURS: [Named<Colour>; 4] =
    [("amber", Colour::AMBER), ("blue", Colour::BLUE), ("white", Colour::WHITE), ("black", Colour::BLACK)];
pub(super) const CROP_SHAPES: [Named<CropShape>; 6] = [
    ("free", CropShape::Free),
    ("original", CropShape::Original),
    ("1:1", CropShape::Sides(1, 1)),
    ("4:3", CropShape::Sides(4, 3)),
    ("3:2", CropShape::Sides(3, 2)),
    ("16:9", CropShape::Sides(16, 9)),
];
/// How much larger than small.
pub(super) const SIZES: [Named<f64>; 3] = [("small", 1.0), ("medium", 2.0), ("large", 4.0)];

/// The name of `what` among the choices.
fn name<T: PartialEq>(choices: &[Named<T>], what: &T) -> &'static str {
    choices.iter().find(|(_, c)| c == what).map_or("", |(n, _)| n)
}

pub(super) fn named<T: Copy>(choices: &[Named<T>], name: &str) -> Option<T> {
    choices.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

/// The tool chosen, and how the next thing it makes will look.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Style {
    pub tool: Tool,
    /// Hide by covering, not blurring.
    pub solid: bool,
    pub form: Form,
    pub colour: Colour,
    /// One of `SIZES`.
    pub size: f64,
    pub crop_shape: CropShape,
}

impl Default for Style {
    fn default() -> Style {
        Style {
            tool: Tool::Hide,
            solid: false,
            form: Form::Box,
            colour: Colour::AMBER,
            size: 2.0,
            crop_shape: CropShape::Free,
        }
    }
}

/// Lines and text look the same on a small picture as on a large one: by its longer side.
fn pen_width(size: f64, (w, h): (u32, u32)) -> f64 {
    (f64::from(w.max(h)) / 400.0 * size).round().max(1.0)
}

fn text_size(size: f64, (w, h): (u32, u32)) -> f64 {
    (f64::from(w.max(h)) / 50.0 * size).round().max(6.0)
}

impl Style {
    /// Each choice's action, and the name of what is chosen.
    pub fn names(&self) -> [(&'static str, &'static str); 6] {
        [
            ("tool", name(&TOOLS, &self.tool)),
            ("cover", name(&COVERS, &self.solid)),
            ("form", name(&FORMS, &self.form)),
            ("colour", name(&COLOURS, &self.colour)),
            ("size", name(&SIZES, &self.size)),
            ("crop-shape", name(&CROP_SHAPES, &self.crop_shape)),
        ]
    }

    pub fn cover(&self, area: Rect) -> Cover {
        if self.solid { Cover::Solid(Colour::BLACK) } else { Cover::blur_for(area) }
    }

    pub fn pen(&self, picture: (u32, u32)) -> Pen {
        Pen { colour: self.colour, width: pen_width(self.size, picture) }
    }

    pub fn outline(&self, a: Point, b: Point) -> Outline {
        match self.form {
            Form::Box => Outline::Box(Rect::between(a, b)),
            Form::Ellipse => Outline::Ellipse(Rect::between(a, b)),
            Form::Line => Outline::Line(a, b),
        }
    }

    /// What the tool makes between two points. None: it makes nothing that way.
    pub fn item(&self, a: Point, b: Point, picture: (u32, u32)) -> Option<Item> {
        let pen = self.pen(picture);
        Some(match self.tool {
            Tool::Hide => {
                let area = Rect::between(a, b);
                Item::Hide { area, cover: self.cover(area) }
            }
            Tool::Arrow => Item::Arrow { from: a, to: b, pen },
            Tool::Shape => Item::Shape { outline: self.outline(a, b), pen },
            Tool::Select | Tool::Text | Tool::Draw | Tool::Crop => return None,
        })
    }

    /// Nothing written yet, with its middle at `middle` high.
    pub fn text(&self, middle: Point, picture: (u32, u32)) -> Item {
        let size = text_size(self.size, picture);
        let at = Point::new(middle.x.round(), (middle.y + size * 0.35).round());
        Item::Text { at, text: String::new(), size, colour: self.colour, turns: 0 }
    }

    /// The choices as `item` has them: the bar shows the chosen one's.
    pub fn learn(&mut self, item: &Item, picture: (u32, u32)) {
        let nearest = |width: f64, of: fn(f64, (u32, u32)) -> f64| {
            let off = |size: f64| (of(size, picture) - width).abs();
            SIZES.iter().map(|s| s.1).min_by(|a, b| off(*a).total_cmp(&off(*b))).expect("some")
        };
        match item {
            Item::Hide { cover, .. } => self.solid = matches!(cover, Cover::Solid(_)),
            Item::Text { size, colour, .. } => {
                (self.colour, self.size) = (*colour, nearest(*size, text_size));
            }
            _ => {}
        }
        if let Some(pen) = item.pen() {
            (self.colour, self.size) = (pen.colour, nearest(pen.width, pen_width));
        }
        if let Item::Shape { outline, .. } = item {
            self.form = match outline {
                Outline::Box(_) => Form::Box,
                Outline::Ellipse(_) => Form::Ellipse,
                Outline::Line(..) => Form::Line,
            };
        }
    }

    /// The choice named `to` for `what`, made for `item` too.
    pub fn set(&mut self, what: &str, to: &str, item: Option<&mut Item>, picture: (u32, u32)) {
        match what {
            "cover" => self.solid = named(&COVERS, to).unwrap_or(self.solid),
            "form" => self.form = named(&FORMS, to).unwrap_or(self.form),
            "colour" => self.colour = named(&COLOURS, to).unwrap_or(self.colour),
            "size" => self.size = named(&SIZES, to).unwrap_or(self.size),
            "crop-shape" => self.crop_shape = named(&CROP_SHAPES, to).unwrap_or(self.crop_shape),
            _ => {}
        }
        match (what, item) {
            ("cover", Some(Item::Hide { area, cover })) => *cover = self.cover(*area),
            ("form", Some(item @ Item::Shape { .. })) => {
                let handles = item.handles();
                if let (Some(a), Some(b), Item::Shape { outline, .. }) =
                    (handles.first(), handles.last(), item)
                {
                    *outline = self.outline(*a, *b);
                }
            }
            ("colour", Some(Item::Text { colour, .. })) => *colour = self.colour,
            ("size", Some(Item::Text { size, .. })) => *size = text_size(self.size, picture),
            ("colour", Some(item)) => {
                if let Some(pen) = item.pen_mut() {
                    pen.colour = self.colour;
                }
            }
            ("size", Some(item)) => {
                if let Some(pen) = item.pen_mut() {
                    pen.width = pen_width(self.size, picture);
                }
            }
            _ => {}
        }
    }
}

/// The tool that makes such an item.
pub(super) fn tool_for(item: &Item) -> Tool {
    match item {
        Item::Hide { .. } => Tool::Hide,
        Item::Text { .. } => Tool::Text,
        Item::Draw { .. } => Tool::Draw,
        Item::Arrow { .. } => Tool::Arrow,
        Item::Shape { .. } => Tool::Shape,
        Item::Other(_) => Tool::Select,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_changes_only_that() {
        let picture = (1000, 500);
        let (a, b) = (Point::new(10.0, 40.0), Point::new(60.0, 20.0));
        let mut s = Style { tool: Tool::Shape, ..Style::default() };
        let mut item = s.item(a, b, picture).unwrap();
        s.set("size", "large", Some(&mut item), picture);
        assert_eq!(s.size, 4.0);
        let pen = Pen { colour: Colour::AMBER, width: 10.0 };
        let area = Rect { x: 10.0, y: 20.0, w: 50.0, h: 20.0 };
        assert_eq!(item, Item::Shape { outline: Outline::Box(area), pen });
        s.set("form", "ellipse", Some(&mut item), picture);
        s.set("cover", "solid", Some(&mut item), picture);
        assert_eq!(item, Item::Shape { outline: Outline::Ellipse(area), pen });
        // And another style learns it from the item, but for the cover.
        let mut other = Style::default();
        other.learn(&item, picture);
        assert_eq!((other.form, other.size, other.solid), (Form::Ellipse, 4.0, false));
        // A width from elsewhere (the picture was edited by others) is the nearest.
        other.learn(&Item::Arrow { from: a, to: b, pen: Pen { width: 2.4, ..pen } }, picture);
        assert_eq!(other.size, 1.0);
    }
}
