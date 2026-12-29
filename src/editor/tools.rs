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
pub(super) enum ShapeKind {
    Box,
    Ellipse,
    Line,
}

/// A choice: its name in the actions, and its value.
type NamedChoice<T> = (&'static str, T);

pub(super) const TOOLS: [NamedChoice<Tool>; 7] = [
    ("select", Tool::Select),
    ("text", Tool::Text),
    ("hide", Tool::Hide),
    ("draw", Tool::Draw),
    ("arrow", Tool::Arrow),
    ("shape", Tool::Shape),
    ("crop", Tool::Crop),
];
pub(super) const COVER_KINDS: [NamedChoice<bool>; 2] = [("blur", false), ("solid", true)];
pub(super) const SHAPE_KINDS: [NamedChoice<ShapeKind>; 3] =
    [("box", ShapeKind::Box), ("ellipse", ShapeKind::Ellipse), ("line", ShapeKind::Line)];
pub(super) const COLOURS: [NamedChoice<Colour>; 4] =
    [("amber", Colour::AMBER), ("blue", Colour::BLUE), ("white", Colour::WHITE), ("black", Colour::BLACK)];
pub(super) const CROP_SHAPES: [NamedChoice<CropShape>; 6] = [
    ("free", CropShape::Free),
    ("original", CropShape::Original),
    ("1:1", CropShape::Ratio(1, 1)),
    ("4:3", CropShape::Ratio(4, 3)),
    ("3:2", CropShape::Ratio(3, 2)),
    ("16:9", CropShape::Ratio(16, 9)),
];
/// How many times larger than small each size is.
pub(super) const SIZE_FACTORS: [NamedChoice<f64>; 3] = [("small", 1.0), ("medium", 2.0), ("large", 4.0)];

/// The name of the choice with this value.
fn choice_name<T: PartialEq>(choices: &[NamedChoice<T>], value: &T) -> &'static str {
    choices.iter().find(|(_, choice)| choice == value).map_or("", |(name, _)| name)
}

pub(super) fn choice_by_name<T: Copy>(choices: &[NamedChoice<T>], name: &str) -> Option<T> {
    choices.iter().find(|(choice_name, _)| *choice_name == name).map(|(_, choice)| *choice)
}

/// The chosen tool, and how the next item that it makes will look.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct ToolOptions {
    pub tool: Tool,
    /// Hidden areas get a solid cover, not a blur.
    pub is_cover_solid: bool,
    pub shape_kind: ShapeKind,
    pub colour: Colour,
    /// One of `SIZE_FACTORS`.
    pub size_factor: f64,
    pub crop_shape: CropShape,
}

impl Default for ToolOptions {
    fn default() -> ToolOptions {
        ToolOptions {
            tool: Tool::Hide,
            is_cover_solid: false,
            shape_kind: ShapeKind::Box,
            colour: Colour::AMBER,
            size_factor: 2.0,
            crop_shape: CropShape::Free,
        }
    }
}

/// How thick a line is, in the picture's pixels. It grows with the picture's longer side, as the text size
/// does, so that both look the same on a small picture as on a large one.
fn pen_width(size_factor: f64, (w, h): (u32, u32)) -> f64 {
    (f64::from(w.max(h)) / 400.0 * size_factor).round().max(1.0)
}

fn text_size(size_factor: f64, (w, h): (u32, u32)) -> f64 {
    (f64::from(w.max(h)) / 50.0 * size_factor).round().max(6.0)
}

impl ToolOptions {
    /// Each option's action, and the name of the choice made for it.
    pub fn chosen_names(&self) -> [(&'static str, &'static str); 6] {
        [
            ("tool", choice_name(&TOOLS, &self.tool)),
            ("cover", choice_name(&COVER_KINDS, &self.is_cover_solid)),
            ("form", choice_name(&SHAPE_KINDS, &self.shape_kind)),
            ("colour", choice_name(&COLOURS, &self.colour)),
            ("size", choice_name(&SIZE_FACTORS, &self.size_factor)),
            ("crop-shape", choice_name(&CROP_SHAPES, &self.crop_shape)),
        ]
    }

    pub fn new_cover(&self, area: Rect) -> Cover {
        if self.is_cover_solid { Cover::Solid(Colour::BLACK) } else { Cover::blur_for(area) }
    }

    pub fn new_pen(&self, picture_size: (u32, u32)) -> Pen {
        Pen { colour: self.colour, width: pen_width(self.size_factor, picture_size) }
    }

    pub fn new_outline(&self, start: Point, end: Point) -> Outline {
        match self.shape_kind {
            ShapeKind::Box => Outline::Box(Rect::between(start, end)),
            ShapeKind::Ellipse => Outline::Ellipse(Rect::between(start, end)),
            ShapeKind::Line => Outline::Line(start, end),
        }
    }

    /// What the tool makes between two points. None: it makes nothing that way.
    pub fn new_item(&self, start: Point, end: Point, picture_size: (u32, u32)) -> Option<Item> {
        let pen = self.new_pen(picture_size);
        Some(match self.tool {
            Tool::Hide => {
                let area = Rect::between(start, end);
                Item::HiddenArea { area, cover: self.new_cover(area) }
            }
            Tool::Arrow => Item::Arrow { from: start, to: end, pen },
            Tool::Shape => Item::Shape { outline: self.new_outline(start, end), pen },
            Tool::Select | Tool::Text | Tool::Draw | Tool::Crop => return None,
        })
    }

    /// An empty text. `left_middle` is the middle of its left edge.
    pub fn new_text(&self, left_middle: Point, picture_size: (u32, u32)) -> Item {
        let font_size = text_size(self.size_factor, picture_size);
        let baseline_start = Point::new(left_middle.x.round(), (left_middle.y + font_size * 0.35).round());
        Item::Text { baseline_start, text: String::new(), font_size, colour: self.colour, quarter_turns: 0 }
    }

    /// Takes the choices from `item`, so that the bar shows how the chosen item looks.
    pub fn copy_from(&mut self, item: &Item, picture_size: (u32, u32)) {
        let nearest_factor = |length: f64, length_for: fn(f64, (u32, u32)) -> f64| {
            let difference = |size_factor: f64| (length_for(size_factor, picture_size) - length).abs();
            SIZE_FACTORS
                .iter()
                .map(|choice| choice.1)
                .min_by(|a, b| difference(*a).total_cmp(&difference(*b)))
                .expect("some")
        };
        match item {
            Item::HiddenArea { cover, .. } => self.is_cover_solid = matches!(cover, Cover::Solid(_)),
            Item::Text { font_size, colour, .. } => {
                (self.colour, self.size_factor) = (*colour, nearest_factor(*font_size, text_size));
            }
            _ => {}
        }
        if let Some(pen) = item.pen() {
            (self.colour, self.size_factor) = (pen.colour, nearest_factor(pen.width, pen_width));
        }
        if let Item::Shape { outline, .. } = item {
            self.shape_kind = match outline {
                Outline::Box(_) => ShapeKind::Box,
                Outline::Ellipse(_) => ShapeKind::Ellipse,
                Outline::Line(..) => ShapeKind::Line,
            };
        }
    }

    /// Makes the choice with this name for `option`, and changes `item` to match.
    pub fn set_option(
        &mut self,
        option: &str,
        choice: &str,
        item: Option<&mut Item>,
        picture_size: (u32, u32),
    ) {
        match option {
            "cover" => {
                self.is_cover_solid = choice_by_name(&COVER_KINDS, choice).unwrap_or(self.is_cover_solid)
            }
            "form" => self.shape_kind = choice_by_name(&SHAPE_KINDS, choice).unwrap_or(self.shape_kind),
            "colour" => self.colour = choice_by_name(&COLOURS, choice).unwrap_or(self.colour),
            "size" => self.size_factor = choice_by_name(&SIZE_FACTORS, choice).unwrap_or(self.size_factor),
            "crop-shape" => self.crop_shape = choice_by_name(&CROP_SHAPES, choice).unwrap_or(self.crop_shape),
            _ => {}
        }
        match (option, item) {
            ("cover", Some(Item::HiddenArea { area, cover })) => *cover = self.new_cover(*area),
            ("form", Some(item @ Item::Shape { .. })) => {
                let handles = item.handles();
                if let (Some(start), Some(end), Item::Shape { outline, .. }) =
                    (handles.first(), handles.last(), item)
                {
                    *outline = self.new_outline(*start, *end);
                }
            }
            ("colour", Some(Item::Text { colour, .. })) => *colour = self.colour,
            ("size", Some(Item::Text { font_size, .. })) => {
                *font_size = text_size(self.size_factor, picture_size)
            }
            ("colour", Some(item)) => {
                if let Some(pen) = item.pen_mut() {
                    pen.colour = self.colour;
                }
            }
            ("size", Some(item)) => {
                if let Some(pen) = item.pen_mut() {
                    pen.width = pen_width(self.size_factor, picture_size);
                }
            }
            _ => {}
        }
    }
}

/// The tool that makes such an item.
pub(super) fn tool_for(item: &Item) -> Tool {
    match item {
        Item::HiddenArea { .. } => Tool::Hide,
        Item::Text { .. } => Tool::Text,
        Item::Freehand { .. } => Tool::Draw,
        Item::Arrow { .. } => Tool::Arrow,
        Item::Shape { .. } => Tool::Shape,
        Item::ForeignSvg(_) => Tool::Select,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_changes_only_that() {
        let picture_size = (1000, 500);
        let (start, end) = (Point::new(10.0, 40.0), Point::new(60.0, 20.0));
        let mut options = ToolOptions { tool: Tool::Shape, ..ToolOptions::default() };
        let mut item = options.new_item(start, end, picture_size).unwrap();
        options.set_option("size", "large", Some(&mut item), picture_size);
        assert_eq!(options.size_factor, 4.0);
        let pen = Pen { colour: Colour::AMBER, width: 10.0 };
        let area = Rect { x: 10.0, y: 20.0, w: 50.0, h: 20.0 };
        assert_eq!(item, Item::Shape { outline: Outline::Box(area), pen });
        options.set_option("form", "ellipse", Some(&mut item), picture_size);
        options.set_option("cover", "solid", Some(&mut item), picture_size);
        assert_eq!(item, Item::Shape { outline: Outline::Ellipse(area), pen });
        // Other options can be copied from the item, all but the cover.
        let mut other_options = ToolOptions::default();
        other_options.copy_from(&item, picture_size);
        assert_eq!(
            (other_options.shape_kind, other_options.size_factor, other_options.is_cover_solid),
            (ShapeKind::Ellipse, 4.0, false)
        );
        // For a line width from another program, the nearest size is chosen.
        other_options
            .copy_from(&Item::Arrow { from: start, to: end, pen: Pen { width: 2.4, ..pen } }, picture_size);
        assert_eq!(other_options.size_factor, 1.0);
    }
}
