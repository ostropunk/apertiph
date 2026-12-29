use image::{Rgba, RgbaImage};

use super::*;
use crate::testutil::turned_image;

const PEN: Pen = Pen { colour: Colour::AMBER, width: 6.0 };
const WHITE: Rgba<u8> = Rgba([255; 4]);

fn point(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}

fn edits_with(size: (u32, u32), item: Item) -> Edits {
    Edits { items: vec![item], ..Edits::new(size) }
}

/// One of each kind.
fn edits_of_every_kind() -> Edits {
    let mut edits = Edits::new((400, 300));
    edits.crop = Some(PixelRect { x: 10, y: 20, w: 300, h: 200 });
    edits.items = vec![
        Item::HiddenArea { area: rect(10.5, 20.25, 30.0, 40.0), cover: Cover::Solid(Colour::BLACK) },
        Item::HiddenArea { area: rect(60.0, 20.0, 30.0, 40.0), cover: Cover::Blur(8.5) },
        Item::Text {
            baseline_start: point(50.0, 60.0),
            text: "Skål & <hej>  \n\n \"två\"".into(),
            font_size: 23.7,
            colour: Colour::WHITE,
            quarter_turns: 0,
        },
        Item::Text {
            baseline_start: point(5.0, 6.0),
            text: "x".into(),
            font_size: 20.0,
            colour: Colour::BLUE,
            quarter_turns: 3,
        },
        Item::Freehand { points: vec![point(1.0, 2.0), point(3.5, 4.25), point(9.0, -2.0)], pen: PEN },
        Item::Arrow { from: point(10.0, 10.0), to: point(90.33, 71.77), pen: PEN },
        Item::Shape { outline: Outline::Box(rect(1.0, 2.0, 30.0, 40.0)), pen: PEN },
        Item::Shape { outline: Outline::Ellipse(rect(1.0, 2.0, 31.0, 40.0)), pen: PEN },
        Item::Shape { outline: Outline::Line(point(1.0, 2.0), point(30.0, 40.0)), pen: PEN },
    ];
    edits
}

#[test]
fn svg_there_and_back() {
    let edits = edits_of_every_kind();
    let svg = edits.to_svg(Some("a &amp; b.jpg"));
    assert_eq!(Edits::from_svg(&svg).unwrap(), edits, "{svg}");
    assert_eq!(Edits::from_svg(&edits.to_svg(None)).unwrap(), edits);
    let empty_edits = Edits::new((4, 3));
    assert_eq!(Edits::from_svg(&empty_edits.to_svg(None)).unwrap(), empty_edits);
}

/// However fine the positions, what was written is still Apertiph's own when read, and stays the same.
#[test]
fn fine_positions_stay_editable() {
    for i in 0..200 {
        let offset = f64::from(i) * 0.7312345 + 0.004999;
        let mut edits = edits_of_every_kind();
        edits.items = vec![
            Item::Arrow {
                from: point(offset, 3.0 * offset),
                to: point(90.0 - offset, offset / 3.0),
                pen: Pen { width: offset, ..PEN },
            },
            Item::Text {
                baseline_start: point(offset, offset),
                text: "a\nb\nc".into(),
                font_size: offset + 1.0,
                colour: Colour::BLUE,
                quarter_turns: 1,
            },
            Item::Shape { outline: Outline::Ellipse(rect(offset, offset, offset / 3.0, offset)), pen: PEN },
            Item::HiddenArea {
                area: rect(offset, offset, offset / 3.0 + 1.0, offset / 7.0 + 1.0),
                cover: Cover::Blur(offset + 8.0),
            },
        ];
        let svg = edits.to_svg(None);
        let read_back = Edits::from_svg(&svg).unwrap();
        assert!(!read_back.items.iter().any(|item| matches!(item, Item::ForeignSvg(_))), "{svg}");
        assert_eq!(read_back.to_svg(None), svg);
    }
}

#[test]
fn others_svg_is_kept() {
    let foreign_svg = r##"<g id="layer"><!-- note --><path class="arrow" d="M0,0 C 1 1 2 2 3 3"/>&amp;</g>"##;
    let svg = format!(
        r##"<?xml version="1.0"?>
        <svg xmlns="http://www.w3.org/2000/svg" xmlns:ink="urn:ink" width="40mm" viewBox="0 0 40 30">
          <!-- top --><image id="picture" width="40" height="30"/>
          {foreign_svg}
          <rect height="3" width="4" y="2" x="1" class="hide" fill="#000000" id="r1"/>
          <rect class="shape" x="1" y="2" width="4" height="3" fill="none" style="stroke:red"/>
        </svg>"##
    );
    let edits = Edits::from_svg(&svg).unwrap();
    assert_eq!(edits.crop, None);
    assert_eq!(edits.items.len(), 4);
    assert_eq!(edits.items[0], Item::ForeignSvg("<!-- top -->".into()));
    assert_eq!(edits.items[1], Item::ForeignSvg(foreign_svg.into()));
    assert_eq!(
        edits.items[2],
        Item::HiddenArea { area: rect(1.0, 2.0, 4.0, 3.0), cover: Cover::Solid(Colour::BLACK) }
    );
    assert!(matches!(&edits.items[3], Item::ForeignSvg(kept_svg) if kept_svg.contains("stroke:red")));
    let written_svg = edits.to_svg(None);
    assert!(
        written_svg.contains(r#"xmlns:ink="urn:ink""#) && written_svg.contains(foreign_svg),
        "{written_svg}"
    );
    assert_eq!(Edits::from_svg(&written_svg).unwrap(), edits);
}

/// A hidden area that another program changed is refused, never just left out.
#[test]
fn a_changed_hidden_area_is_refused() {
    let svg =
        edits_with((40, 30), Item::HiddenArea { area: rect(1.0, 2.0, 9.0, 9.0), cover: Cover::Blur(8.0) })
            .to_svg(None);
    for (from, to) in [
        (r#"class="hide""#, r#"class="hide" transform="translate(9 9)""#),
        (r#"class="hide""#, r#"class="mine""#),
        (r#"class="hide" x="1""#, r#"class="hide" x="5""#),
    ] {
        let changed_svg = svg.replacen(from, to, 1);
        assert_ne!(changed_svg, svg);
        assert!(matches!(Edits::from_svg(&changed_svg), Err(Error::HiddenAreaChanged)), "{changed_svg}");
    }
    // Covers that hide nothing: without a size, turned inside out, or hardly blurred.
    let area_sized = |w: f64, h: f64| Rect { x: 9.0, y: 9.0, w, h };
    for (area, cover) in [
        (area_sized(-5.0, 5.0), Cover::Solid(Colour::BLACK)),
        (area_sized(5.0, -5.0), Cover::Blur(8.0)),
        (area_sized(0.0, 5.0), Cover::Solid(Colour::BLACK)),
        (area_sized(5.0, 5.0), Cover::Blur(0.0)),
        (area_sized(5.0, 5.0), Cover::Blur(-8.0)),
        (area_sized(5.0, 5.0), Cover::Blur(1.0)),
    ] {
        let svg = edits_with((40, 30), Item::HiddenArea { area, cover }).to_svg(None);
        assert!(matches!(Edits::from_svg(&svg), Err(Error::HiddenAreaChanged)), "{svg}");
    }
    let wrapped_svg =
        svg.replace("<svg class", "<g><svg class").replace("</svg>\n</svg>", "</svg></g>\n</svg>");
    assert!(matches!(Edits::from_svg(&wrapped_svg), Err(Error::HiddenAreaChanged)), "{wrapped_svg}");
}

#[test]
fn broken_svg_is_an_error() {
    let namespace = r#"xmlns="http://www.w3.org/2000/svg""#;
    for svg in [
        "".to_string(),
        "no".to_string(),
        "<html/>".to_string(),
        format!("<svg {namespace}/>"),
        format!(r#"<svg {namespace} viewBox="0 0 3 3"><image id="picture" width="0" height="3"/></svg>"#),
        format!(
            r#"<svg {namespace} viewBox="0 0 3 3"><image id="picture" width="3" height="3" x="1"/></svg>"#
        ),
        format!(r#"<svg {namespace}><image id="picture" width="3" height="3"/></svg>"#),
        format!(r#"<svg {namespace} viewBox="3 0 -2 2"><image id="picture" width="3" height="3"/></svg>"#),
        format!(r#"<svg {namespace} viewBox="0 0 2"><image id="picture" width="3" height="3"/></svg>"#),
        format!(r#"<svg {namespace} viewBox="9 9 1 1"><image id="picture" width="3" height="3"/></svg>"#),
        format!(r#"<svg {namespace} viewBox="0 0 3 3"><image id="picture" width="3" height="3"/><g>"#),
    ] {
        assert!(matches!(Edits::from_svg(&svg), Err(Error::Unreadable(_))), "{svg}");
    }
}

/// Pixels next to each other differ in colour, so that any that is left of the original is noticed.
fn sample_image(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 7 % 256) as u8, (y * 5 % 256) as u8, 200, 255]))
}

#[test]
fn a_solid_cover_leaves_nothing() {
    // Edges between pixels: the pixels it only touches go too.
    let area = rect(10.4, 10.6, 20.2, 9.1);
    let image = sample_image(60, 40);
    let drawn_image = edits_with((60, 40), Item::HiddenArea { area, cover: Cover::Solid(Colour::BLACK) })
        .draw_on(image.clone());
    for (x, y, pixel) in drawn_image.unwrap().enumerate_pixels() {
        let is_inside = (10..31).contains(&x) && (10..20).contains(&y);
        assert_eq!(*pixel, if is_inside { Rgba([0, 0, 0, 255]) } else { *image.get_pixel(x, y) }, "{x},{y}");
    }
}

/// Clear stripes become one even tone when blurred, also in a corner of the picture.
#[test]
fn a_blur_leaves_no_stripes() {
    let image =
        RgbaImage::from_fn(200, 100, |x, _| if x / 4 % 2 == 0 { WHITE } else { Rgba([0, 0, 0, 255]) });
    for area in [rect(50.0, 20.0, 80.0, 40.0), rect(0.0, 0.0, 40.0, 30.0), rect(-5.0, 80.0, 900.0, 90.0)] {
        let edits = edits_with((200, 100), Item::HiddenArea { area, cover: Cover::blur_for(area) });
        let drawn_image = edits.draw_on(image.clone()).unwrap();
        let blurred_area = area.to_pixel_rect((200, 100)).unwrap();
        for (x, y, pixel) in drawn_image.enumerate_pixels() {
            let is_inside = (blurred_area.x..blurred_area.x + blurred_area.w).contains(&x)
                && (blurred_area.y..blurred_area.y + blurred_area.h).contains(&y);
            if is_inside {
                // One stripe further on, the original has the other colour.
                let next_stripe_pixel = drawn_image
                    .get_pixel(if x + 4 < blurred_area.x + blurred_area.w { x + 4 } else { x - 4 }, y);
                assert!(
                    pixel[0].abs_diff(next_stripe_pixel[0]) < 12 && pixel[3] == 255,
                    "{area:?} {x},{y}: {pixel:?} {next_stripe_pixel:?}"
                );
            } else {
                assert_eq!(pixel, image.get_pixel(x, y));
            }
        }
    }
}

/// A blur beside a solid cover spreads the cover's colour, not what is under it.
#[test]
fn a_blur_beside_a_cover_gives_nothing_away() {
    let covered_area = rect(20.0, 0.0, 20.0, 40.0);
    let edits = Edits {
        items: vec![
            Item::HiddenArea { area: rect(0.0, 0.0, 25.0, 40.0), cover: Cover::Blur(8.0) },
            Item::HiddenArea { area: covered_area, cover: Cover::Solid(Colour::BLACK) },
        ],
        ..Edits::new((40, 40))
    };
    let mut other_image = sample_image(40, 40);
    for (x, _, pixel) in other_image.enumerate_pixels_mut() {
        if x >= 20 {
            *pixel = WHITE;
        }
    }
    assert_eq!(edits.draw_on(sample_image(40, 40)).unwrap(), edits.draw_on(other_image).unwrap());
}

#[test]
fn a_blur_ignores_what_see_through_pixels_hold() {
    let image = RgbaImage::from_fn(40, 40, |x, _| if x < 20 { WHITE } else { Rgba([255, 0, 0, 0]) });
    let area = rect(0.0, 0.0, 40.0, 40.0);
    let drawn_image =
        edits_with((40, 40), Item::HiddenArea { area, cover: Cover::Blur(8.0) }).draw_on(image).unwrap();
    assert!(drawn_image.pixels().all(|pixel| pixel[3] == 0 || pixel[1].abs_diff(pixel[0]) < 3));
}

#[test]
fn drawn_where_it_should_be_and_cropped() {
    let mut edits = edits_with(
        (100, 80),
        Item::Shape { outline: Outline::Line(point(50.0, 40.0), point(90.0, 40.0)), pen: PEN },
    );
    let blank_image = || RgbaImage::from_pixel(100, 80, WHITE);
    let amber = Rgba([0xff, 0xb0, 0, 255]);
    let drawn_image = edits.draw_on(blank_image()).unwrap();
    assert_eq!(
        (*drawn_image.get_pixel(70, 40), *drawn_image.get_pixel(40, 40), *drawn_image.get_pixel(70, 50)),
        (amber, WHITE, WHITE)
    );
    edits.crop = Some(PixelRect { x: 45, y: 30, w: 50, h: 20 });
    let drawn_image = edits.draw_on(blank_image()).unwrap();
    assert_eq!(drawn_image.dimensions(), (50, 20));
    assert_eq!((*drawn_image.get_pixel(25, 10), *drawn_image.get_pixel(1, 1)), (amber, WHITE));
    // On a picture that is see-through everywhere: the line has its full colour, and the rest stays
    // see-through.
    let drawn_image = edits.draw_on(RgbaImage::new(100, 80)).unwrap();
    assert_eq!((*drawn_image.get_pixel(25, 10), drawn_image.get_pixel(1, 1)[3]), (amber, 0));
}

#[test]
fn text_and_dots_are_drawn() {
    let blank_image = || RgbaImage::from_pixel(200, 100, WHITE);
    let drawn_pixel_count = |item| {
        edits_with((200, 100), item)
            .draw_on(blank_image())
            .unwrap()
            .pixels()
            .filter(|pixel| **pixel != WHITE)
            .count()
    };
    let text_item = |quarter_turns| Item::Text {
        baseline_start: point(100.0, 50.0),
        text: "Apertiph".into(),
        font_size: 20.0,
        colour: Colour::BLACK,
        quarter_turns,
    };
    assert!(drawn_pixel_count(text_item(0)) > 100);
    assert!(drawn_pixel_count(text_item(1)) > 100);
    assert!(drawn_pixel_count(Item::Freehand { points: vec![point(50.0, 50.0)], pen: PEN }) > 20);
}

/// A line across the edge between two tiles. The first tiles have nothing in them.
#[test]
fn a_wide_picture_is_drawn_in_pieces() {
    let line = Outline::Line(point(4000.0, 10.0), point(4990.0, 10.0));
    let drawn_image = edits_with((5000, 20), Item::Shape { outline: line, pen: PEN })
        .draw_on(RgbaImage::from_pixel(5000, 20, WHITE))
        .unwrap();
    assert!((4000..4990).all(|x| *drawn_image.get_pixel(x, 10) == Rgba([0xff, 0xb0, 0, 255])));
    assert!((0..3990).all(|x| *drawn_image.get_pixel(x, 10) == WHITE));
}

#[test]
fn another_size_is_refused() {
    assert!(matches!(Edits::new((4, 3)).draw_on(sample_image(3, 4)), Err(Error::WrongSize)));
}

/// Turning the edits, then drawing them on the turned picture, is the same as turning the
/// finished one: also another program's SVG, and with a crop.
#[test]
fn edits_turn_with_the_picture() {
    let mut edits = Edits::new((120, 80));
    edits.crop = Some(PixelRect { x: 5, y: 10, w: 100, h: 60 });
    edits.items = vec![
        Item::HiddenArea { area: rect(10.0, 20.0, 30.0, 12.0), cover: Cover::Solid(Colour::BLACK) },
        Item::Shape { outline: Outline::Box(rect(50.0, 30.0, 20.0, 10.0)), pen: PEN },
        Item::Shape { outline: Outline::Line(point(20.0, 50.0), point(60.0, 50.0)), pen: PEN },
        Item::ForeignSvg(r##"<rect x="80" y="20" width="10" height="30" fill="#0000ff"/>"##.into()),
    ];
    let image = sample_image(120, 80);
    let expected = edits.draw_on(image.clone()).unwrap();
    for quarter_turns in 1..4 {
        let image_after_turn = turned_image(&image, quarter_turns);
        let mut turned_edits = edits.clone();
        turned_edits.turn(quarter_turns, (0, 0));
        let (drawn_image, expected) =
            (turned_edits.draw_on(image_after_turn).unwrap(), turned_image(&expected, quarter_turns));
        assert_eq!(drawn_image.dimensions(), expected.dimensions());
        let is_different = |drawn_pixel: &Rgba<u8>, expected_pixel: &Rgba<u8>| {
            (0..4).any(|i| drawn_pixel[i].abs_diff(expected_pixel[i]) > 3)
        };
        assert_eq!(
            drawn_image
                .pixels()
                .zip(expected.pixels())
                .filter(|(drawn_pixel, expected_pixel)| is_different(drawn_pixel, expected_pixel))
                .count(),
            0,
            "{quarter_turns} turns"
        );
        turned_edits.turn(4 - quarter_turns, (0, 0));
        assert_eq!(
            (&turned_edits.items[..3], turned_edits.crop, turned_edits.picture_size),
            (&edits.items[..3], edits.crop, edits.picture_size)
        );
    }
}

/// A turned JPEG that lost a strip: what was hidden is still where its pixels went.
#[test]
fn a_trimmed_turn_moves_the_edits() {
    // 100 x 50, turned right, would be 50 x 100; 2 pixels were lost at the left.
    let mut edits =
        edits_with((100, 50), Item::HiddenArea { area: rect(10.0, 20.0, 5.0, 6.0), cover: Cover::Blur(8.0) });
    edits.turn(1, (2, 0));
    assert_eq!(edits.items, [Item::HiddenArea { area: rect(22.0, 10.0, 6.0, 5.0), cover: Cover::Blur(8.0) }]);
    assert_eq!(edits.picture_size, (48, 100));
}

/// A crop to what a trimmed turn lost doesn't become all of the picture.
#[test]
fn a_crop_that_was_trimmed_away_shows_nothing_more() {
    // Turned right, the bottom 5 of 50 pixels are the left ones, which are lost.
    let mut edits = Edits::new((100, 50));
    edits.crop = Some(PixelRect { x: 10, y: 46, w: 30, h: 4 });
    edits.turn(1, (5, 0));
    assert_eq!((edits.picture_size, edits.crop), ((45, 100), Some(PixelRect { x: 0, y: 10, w: 1, h: 30 })));
}

/// What is cropped away or hidden leaves nothing in the finished picture: it comes out the same,
/// bit for bit, whatever was there.
#[test]
fn nothing_of_what_is_taken_away_is_left() {
    let size = (200, 150);
    let crop = PixelRect { x: 40, y: 30, w: 100, h: 80 };
    let mut edits = Edits::new(size);
    edits.crop = Some(crop);
    edits.items = vec![
        // Over the crop's edge, where the blur takes in what is around it; and one all outside.
        Item::HiddenArea { area: rect(20.0, 20.0, 60.0, 40.0), cover: Cover::Blur(12.0) },
        Item::HiddenArea { area: rect(100.0, 60.0, 60.0, 30.0), cover: Cover::Solid(Colour::BLACK) },
        Item::HiddenArea { area: rect(150.0, 120.0, 30.0, 20.0), cover: Cover::Blur(8.0) },
        Item::Shape { outline: Outline::Line(point(0.0, 0.0), point(200.0, 150.0)), pen: PEN },
    ];
    let image = sample_image(size.0, size.1);
    let mut other_image = image.clone();
    for (x, y, pixel) in other_image.enumerate_pixels_mut() {
        let is_kept = (40..140).contains(&x) && (30..110).contains(&y);
        let is_covered = (100..160).contains(&x) && (60..90).contains(&y);
        if !is_kept || is_covered {
            *pixel = Rgba([255 - pixel[0], 255 - pixel[1], x as u8, 255]);
        }
    }
    let temp_dir = crate::testutil::TempDir::new("edits-left");
    for name in ["a.png", "a.jpg", "a.webp"] {
        let saved_bytes = |image: &RgbaImage| {
            save_copy(&edits.draw_on(image.clone()).unwrap(), &temp_dir.path().join(name)).unwrap();
            std::fs::read(temp_dir.path().join(name)).unwrap()
        };
        assert!(saved_bytes(&image) == saved_bytes(&other_image), "{name}");
    }
}

#[test]
fn steps_back_and_forward() {
    let (first_edits, second_edits) =
        (Edits::new((4, 3)), edits_with((4, 3), Item::ForeignSvg("<g/>".into())));
    let mut history = History::new(first_edits.clone());
    assert!(!history.undo() && !history.redo());
    history.add_step(second_edits.clone());
    history.add_step(second_edits.clone()); // no change, no step
    assert!(history.undo());
    assert_eq!(history.current(), &first_edits);
    assert!(!history.undo());
    assert!(history.redo());
    assert_eq!(history.current(), &second_edits);
    history.replace_current(first_edits.clone());
    assert!(history.can_undo() && !history.can_redo());
    history.undo();
    history.add_step(Edits { crop: Some(PixelRect { x: 0, y: 0, w: 1, h: 1 }), ..first_edits.clone() });
    assert!(!history.redo()); // another way was taken
}

/// Strong enough to be made on a smaller picture: still even, still only inside the area.
#[test]
fn a_strong_blur_is_as_even() {
    let image =
        RgbaImage::from_fn(600, 500, |x, _| if x / 8 % 2 == 0 { WHITE } else { Rgba([0, 0, 0, 255]) });
    let area = rect(101.0, 90.0, 401.0, 300.0);
    let drawn_image = edits_with((600, 500), Item::HiddenArea { area, cover: Cover::blur_for(area) })
        .draw_on(image.clone())
        .unwrap();
    for (x, y, pixel) in drawn_image.enumerate_pixels() {
        if (101..502).contains(&x) && (90..390).contains(&y) {
            assert!((118..138).contains(&pixel[0]) && pixel[3] == 255, "{x},{y}: {pixel:?}");
        } else {
            assert_eq!(pixel, image.get_pixel(x, y));
        }
    }
}

#[test]
fn saved_by_its_ending_without_what_was_see_through() {
    let temp_dir = crate::testutil::TempDir::new("edits-save");
    let mut image = sample_image(30, 20);
    image.put_pixel(3, 3, Rgba([200, 0, 0, 0]));
    for name in ["a.png", "a.webp", "a.JPG"] {
        let target = temp_dir.path().join(name);
        std::fs::write(&target, "older").unwrap();
        save_copy(&image, &target).unwrap();
        let read_back =
            image::ImageReader::open(&target).unwrap().with_guessed_format().unwrap().decode().unwrap();
        assert_eq!((read_back.width(), read_back.height()), (30, 20), "{name}");
        if name != "a.JPG" {
            assert_eq!(read_back.into_rgba8(), image, "{name}");
        }
    }
    let clear_image = RgbaImage::from_pixel(16, 16, Rgba([200, 0, 0, 0]));
    save_copy(&clear_image, &temp_dir.path().join("b.jpg")).unwrap();
    let read_back = image::open(temp_dir.path().join("b.jpg")).unwrap().into_rgb8();
    assert!(read_back.pixels().all(|pixel| pixel.0.iter().all(|channel| *channel > 250)));
    assert!(save_copy(&image, &temp_dir.path().join("a.txt")).is_err());
}

#[test]
fn the_topmost_item_is_found() {
    let mut edits = Edits::new((400, 300));
    let cover_item = |area| Item::HiddenArea { area, cover: Cover::Solid(Colour::BLACK) };
    let shape_item = |outline| Item::Shape { outline, pen: PEN };
    edits.items = vec![
        Item::Arrow { from: point(0.0, 100.0), to: point(100.0, 0.0), pen: PEN },
        cover_item(rect(10.0, 10.0, 100.0, 100.0)),
        cover_item(rect(20.0, 20.0, 60.0, 60.0)),
        shape_item(Outline::Box(rect(200.0, 100.0, 100.0, 100.0))),
        shape_item(Outline::Ellipse(rect(210.0, 110.0, 80.0, 40.0))),
        Item::Freehand { points: vec![point(350.0, 250.0)], pen: PEN },
        Item::ForeignSvg("<g/>".into()),
        Item::Text {
            baseline_start: point(20.0, 250.0),
            text: "Hej".into(),
            font_size: 40.0,
            colour: Colour::BLUE,
            quarter_turns: 0,
        },
    ];
    assert_eq!(edits.item_index_at(point(50.0, 52.0), 2.0), Some(0), "the arrow lies on the covers");
    assert_eq!(edits.item_index_at(point(30.0, 30.0), 2.0), Some(2));
    assert_eq!(edits.item_index_at(point(105.0, 105.0), 2.0), Some(1));
    assert_eq!(edits.item_index_at(point(204.0, 180.0), 2.0), Some(3), "a box by its line");
    assert_eq!(edits.item_index_at(point(250.0, 130.0), 2.0), None, "not by what is in it");
    assert_eq!(edits.item_index_at(point(250.0, 108.0), 2.0), Some(4));
    assert_eq!(edits.item_index_at(point(352.0, 252.0), 2.0), Some(5));
    assert_eq!(edits.item_index_at(point(30.0, 235.0), 2.0), Some(7));
    assert_eq!(edits.item_index_at(point(30.0, 285.0), 2.0), None);
}

#[test]
fn items_are_sized_and_moved_within_the_picture() {
    let picture_size = (100, 50);
    let cover_item = Item::HiddenArea { area: rect(0.0, 10.0, 31.0, 40.0), cover: Cover::Blur(10.0) };
    let bounds_of = |item: Item| item.bounds().unwrap();
    assert_eq!(bounds_of(cover_item.moved_by(500.0, -500.0, picture_size)), rect(69.0, 0.0, 31.0, 40.0));
    assert_eq!(bounds_of(cover_item.moved_by(1.4, 0.0, picture_size)).x, 1.0);
    let sized_cover = cover_item.with_handle_at(3, point(180.0, 30.4), false, picture_size);
    assert_eq!(sized_cover, Item::HiddenArea { area: rect(0.0, 10.0, 100.0, 20.0), cover: Cover::Blur(8.0) });
    assert_eq!(
        bounds_of(cover_item.with_handle_at(0, point(-9.0, 0.0), false, picture_size)),
        rect(0.0, 0.0, 31.0, 50.0)
    );
    // Constrained: a square as large as there is room for; a line that is level, upright or diagonal.
    assert_eq!(
        bounds_of(cover_item.with_handle_at(3, point(90.0, 20.0), true, picture_size)),
        rect(0.0, 10.0, 40.0, 40.0)
    );
    let arrow = Item::Arrow { from: point(10.0, 10.0), to: point(50.0, 14.0), pen: PEN };
    let constrained_arrow = arrow.with_handle_at(1, point(60.0, 13.0), true, picture_size);
    assert_eq!(constrained_arrow, Item::Arrow { from: point(10.0, 10.0), to: point(60.0, 10.0), pen: PEN });
    let dragged_arrow = arrow.with_handle_at(0, point(90.0, 40.0), false, picture_size);
    assert_eq!(dragged_arrow, Item::Arrow { from: point(90.0, 40.0), to: point(50.0, 14.0), pen: PEN });
    // The middle stays in the picture.
    assert_eq!(bounds_of(arrow.moved_by(-500.0, 0.0, picture_size)), rect(-20.0, 10.0, 40.0, 4.0));
    let text = Item::Text {
        baseline_start: point(5.0, 40.0),
        text: "Hej".into(),
        font_size: 20.0,
        colour: Colour::BLUE,
        quarter_turns: 0,
    };
    assert!(
        matches!(text.moved_by(3.0, -2.0, picture_size), Item::Text { baseline_start, .. } if baseline_start == point(8.0, 38.0))
    );
}

/// Another program's drawing, or a damaged one, may not end Apertiph by how deep it goes; and one that is
/// turned many times can still be read.
#[test]
fn things_inside_one_another_have_a_limit() {
    let read_nested = |depth: usize| {
        let nested_item = Item::ForeignSvg(format!("{}{}", "<g>".repeat(depth), "</g>".repeat(depth)));
        Edits::from_svg(&edits_with((40, 30), nested_item).to_svg(None))
    };
    for depth in [1000, 20_000, 200_000] {
        let error = read_nested(depth).unwrap_err();
        assert_eq!(error.to_string(), t!("edits.unreadable", error = t!("edits.too_nested")), "{depth}");
    }
    let mut edits = read_nested(900).unwrap();
    for _ in 0..40 {
        edits.turn(1, (0, 0));
    }
    assert_eq!(Edits::from_svg(&edits.to_svg(None)).unwrap(), edits);
}
