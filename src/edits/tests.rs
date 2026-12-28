use image::{Rgba, RgbaImage};

use super::*;
use crate::testutil::turned;

const PEN: Pen = Pen { colour: Colour::AMBER, width: 6.0 };
const WHITE: Rgba<u8> = Rgba([255; 4]);

fn p(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}

fn one(size: (u32, u32), item: Item) -> Edits {
    Edits { items: vec![item], ..Edits::new(size) }
}

/// One of each kind.
fn all() -> Edits {
    let mut e = Edits::new((400, 300));
    e.crop = Some(Area { x: 10, y: 20, w: 300, h: 200 });
    e.items = vec![
        Item::Hide { area: r(10.5, 20.25, 30.0, 40.0), cover: Cover::Solid(Colour::BLACK) },
        Item::Hide { area: r(60.0, 20.0, 30.0, 40.0), cover: Cover::Blur(8.5) },
        Item::Text {
            at: p(50.0, 60.0),
            text: "Skål & <hej>  \n\n \"två\"".into(),
            size: 23.7,
            colour: Colour::WHITE,
            turns: 0,
        },
        Item::Text { at: p(5.0, 6.0), text: "x".into(), size: 20.0, colour: Colour::BLUE, turns: 3 },
        Item::Draw { points: vec![p(1.0, 2.0), p(3.5, 4.25), p(9.0, -2.0)], pen: PEN },
        Item::Arrow { from: p(10.0, 10.0), to: p(90.33, 71.77), pen: PEN },
        Item::Shape { outline: Outline::Box(r(1.0, 2.0, 30.0, 40.0)), pen: PEN },
        Item::Shape { outline: Outline::Ellipse(r(1.0, 2.0, 31.0, 40.0)), pen: PEN },
        Item::Shape { outline: Outline::Line(p(1.0, 2.0), p(30.0, 40.0)), pen: PEN },
    ];
    e
}

#[test]
fn svg_there_and_back() {
    let e = all();
    let svg = e.to_svg(Some("a &amp; b.jpg"));
    assert_eq!(Edits::from_svg(&svg).unwrap(), e, "{svg}");
    assert_eq!(Edits::from_svg(&e.to_svg(None)).unwrap(), e);
    let empty = Edits::new((4, 3));
    assert_eq!(Edits::from_svg(&empty.to_svg(None)).unwrap(), empty);
}

/// However fine the positions, what was written is still Apertiph's own when read, and stays the same.
#[test]
fn fine_positions_stay_editable() {
    for i in 0..200 {
        let f = f64::from(i) * 0.7312345 + 0.004999;
        let mut e = all();
        e.items = vec![
            Item::Arrow { from: p(f, 3.0 * f), to: p(90.0 - f, f / 3.0), pen: Pen { width: f, ..PEN } },
            Item::Text { at: p(f, f), text: "a\nb\nc".into(), size: f + 1.0, colour: Colour::BLUE, turns: 1 },
            Item::Shape { outline: Outline::Ellipse(r(f, f, f / 3.0, f)), pen: PEN },
            Item::Hide { area: r(f, f, f / 3.0 + 1.0, f / 7.0 + 1.0), cover: Cover::Blur(f + 8.0) },
        ];
        let svg = e.to_svg(None);
        let back = Edits::from_svg(&svg).unwrap();
        assert!(!back.items.iter().any(|i| matches!(i, Item::Other(_))), "{svg}");
        assert_eq!(back.to_svg(None), svg);
    }
}

#[test]
fn others_svg_is_kept() {
    let theirs = r##"<g id="layer"><!-- note --><path class="arrow" d="M0,0 C 1 1 2 2 3 3"/>&amp;</g>"##;
    let svg = format!(
        r##"<?xml version="1.0"?>
        <svg xmlns="http://www.w3.org/2000/svg" xmlns:ink="urn:ink" width="40mm" viewBox="0 0 40 30">
          <!-- top --><image id="picture" width="40" height="30"/>
          {theirs}
          <rect height="3" width="4" y="2" x="1" class="hide" fill="#000000" id="r1"/>
          <rect class="shape" x="1" y="2" width="4" height="3" fill="none" style="stroke:red"/>
        </svg>"##
    );
    let e = Edits::from_svg(&svg).unwrap();
    assert_eq!(e.crop, None);
    assert_eq!(e.items.len(), 4);
    assert_eq!(e.items[0], Item::Other("<!-- top -->".into()));
    assert_eq!(e.items[1], Item::Other(theirs.into()));
    assert_eq!(e.items[2], Item::Hide { area: r(1.0, 2.0, 4.0, 3.0), cover: Cover::Solid(Colour::BLACK) });
    assert!(matches!(&e.items[3], Item::Other(raw) if raw.contains("stroke:red")));
    let out = e.to_svg(None);
    assert!(out.contains(r#"xmlns:ink="urn:ink""#) && out.contains(theirs), "{out}");
    assert_eq!(Edits::from_svg(&out).unwrap(), e);
}

/// What hides something and was changed elsewhere is refused, never just left out.
#[test]
fn a_changed_hide_is_refused() {
    let svg = one((40, 30), Item::Hide { area: r(1.0, 2.0, 9.0, 9.0), cover: Cover::Blur(8.0) }).to_svg(None);
    for (from, to) in [
        (r#"class="hide""#, r#"class="hide" transform="translate(9 9)""#),
        (r#"class="hide""#, r#"class="mine""#),
        (r#"class="hide" x="1""#, r#"class="hide" x="5""#),
    ] {
        let changed = svg.replacen(from, to, 1);
        assert_ne!(changed, svg);
        assert!(matches!(Edits::from_svg(&changed), Err(Error::HiddenChanged)), "{changed}");
    }
    // Covers that hide nothing: without a size, turned inside out, or hardly blurred.
    let area = |w: f64, h: f64| Rect { x: 9.0, y: 9.0, w, h };
    for (area, cover) in [
        (area(-5.0, 5.0), Cover::Solid(Colour::BLACK)),
        (area(5.0, -5.0), Cover::Blur(8.0)),
        (area(0.0, 5.0), Cover::Solid(Colour::BLACK)),
        (area(5.0, 5.0), Cover::Blur(0.0)),
        (area(5.0, 5.0), Cover::Blur(-8.0)),
        (area(5.0, 5.0), Cover::Blur(1.0)),
    ] {
        let svg = one((40, 30), Item::Hide { area, cover }).to_svg(None);
        assert!(matches!(Edits::from_svg(&svg), Err(Error::HiddenChanged)), "{svg}");
    }
    let wrapped = svg.replace("<svg class", "<g><svg class").replace("</svg>\n</svg>", "</svg></g>\n</svg>");
    assert!(matches!(Edits::from_svg(&wrapped), Err(Error::HiddenChanged)), "{wrapped}");
}

#[test]
fn broken_svg_is_an_error() {
    let ns = r#"xmlns="http://www.w3.org/2000/svg""#;
    for svg in [
        "".to_string(),
        "no".to_string(),
        "<html/>".to_string(),
        format!("<svg {ns}/>"),
        format!(r#"<svg {ns} viewBox="0 0 3 3"><image id="picture" width="0" height="3"/></svg>"#),
        format!(r#"<svg {ns} viewBox="0 0 3 3"><image id="picture" width="3" height="3" x="1"/></svg>"#),
        format!(r#"<svg {ns}><image id="picture" width="3" height="3"/></svg>"#),
        format!(r#"<svg {ns} viewBox="3 0 -2 2"><image id="picture" width="3" height="3"/></svg>"#),
        format!(r#"<svg {ns} viewBox="0 0 2"><image id="picture" width="3" height="3"/></svg>"#),
        format!(r#"<svg {ns} viewBox="9 9 1 1"><image id="picture" width="3" height="3"/></svg>"#),
        format!(r#"<svg {ns} viewBox="0 0 3 3"><image id="picture" width="3" height="3"/><g>"#),
    ] {
        assert!(matches!(Edits::from_svg(&svg), Err(Error::Unreadable(_))), "{svg}");
    }
}

/// Every pixel its own colour, so that any left of the original is noticed.
fn picture(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 7 % 256) as u8, (y * 5 % 256) as u8, 200, 255]))
}

#[test]
fn a_solid_cover_leaves_nothing() {
    // Edges between pixels: the pixels it only touches go too.
    let area = r(10.4, 10.6, 20.2, 9.1);
    let img = picture(60, 40);
    let out = one((60, 40), Item::Hide { area, cover: Cover::Solid(Colour::BLACK) }).draw(img.clone());
    for (x, y, px) in out.unwrap().enumerate_pixels() {
        let inside = (10..31).contains(&x) && (10..20).contains(&y);
        assert_eq!(*px, if inside { Rgba([0, 0, 0, 255]) } else { *img.get_pixel(x, y) }, "{x},{y}");
    }
}

/// Stripes one can count are one even tone once blurred, also in a corner of the picture.
#[test]
fn a_blur_leaves_no_stripes() {
    let img = RgbaImage::from_fn(200, 100, |x, _| if x / 4 % 2 == 0 { WHITE } else { Rgba([0, 0, 0, 255]) });
    for area in [r(50.0, 20.0, 80.0, 40.0), r(0.0, 0.0, 40.0, 30.0), r(-5.0, 80.0, 900.0, 90.0)] {
        let edits = one((200, 100), Item::Hide { area, cover: Cover::blur_for(area) });
        let out = edits.draw(img.clone()).unwrap();
        let a = area.pixels((200, 100)).unwrap();
        for (x, y, px) in out.enumerate_pixels() {
            let inside = (a.x..a.x + a.w).contains(&x) && (a.y..a.y + a.h).contains(&y);
            if inside {
                // A stripe further on is the other colour in the original.
                let next = out.get_pixel(if x + 4 < a.x + a.w { x + 4 } else { x - 4 }, y);
                assert!(px[0].abs_diff(next[0]) < 12 && px[3] == 255, "{area:?} {x},{y}: {px:?} {next:?}");
            } else {
                assert_eq!(px, img.get_pixel(x, y));
            }
        }
    }
}

/// A blur beside a solid cover spreads the cover's colour, not what is under it.
#[test]
fn a_blur_beside_a_cover_gives_nothing_away() {
    let under = r(20.0, 0.0, 20.0, 40.0);
    let edits = Edits {
        items: vec![
            Item::Hide { area: r(0.0, 0.0, 25.0, 40.0), cover: Cover::Blur(8.0) },
            Item::Hide { area: under, cover: Cover::Solid(Colour::BLACK) },
        ],
        ..Edits::new((40, 40))
    };
    let mut other = picture(40, 40);
    for (x, _, px) in other.enumerate_pixels_mut() {
        if x >= 20 {
            *px = WHITE;
        }
    }
    assert_eq!(edits.draw(picture(40, 40)).unwrap(), edits.draw(other).unwrap());
}

#[test]
fn a_blur_ignores_what_see_through_pixels_hold() {
    let img = RgbaImage::from_fn(40, 40, |x, _| if x < 20 { WHITE } else { Rgba([255, 0, 0, 0]) });
    let area = r(0.0, 0.0, 40.0, 40.0);
    let out = one((40, 40), Item::Hide { area, cover: Cover::Blur(8.0) }).draw(img).unwrap();
    assert!(out.pixels().all(|p| p[3] == 0 || p[1].abs_diff(p[0]) < 3));
}

#[test]
fn drawn_where_it_should_be_and_cropped() {
    let mut e =
        one((100, 80), Item::Shape { outline: Outline::Line(p(50.0, 40.0), p(90.0, 40.0)), pen: PEN });
    let blank = || RgbaImage::from_pixel(100, 80, WHITE);
    let amber = Rgba([0xff, 0xb0, 0, 255]);
    let out = e.draw(blank()).unwrap();
    assert_eq!(
        (*out.get_pixel(70, 40), *out.get_pixel(40, 40), *out.get_pixel(70, 50)),
        (amber, WHITE, WHITE)
    );
    e.crop = Some(Area { x: 45, y: 30, w: 50, h: 20 });
    let out = e.draw(blank()).unwrap();
    assert_eq!(out.dimensions(), (50, 20));
    assert_eq!((*out.get_pixel(25, 10), *out.get_pixel(1, 1)), (amber, WHITE));
    // On nothing: the colour whole, as see-through as the line's edge.
    let out = e.draw(RgbaImage::new(100, 80)).unwrap();
    assert_eq!((*out.get_pixel(25, 10), out.get_pixel(1, 1)[3]), (amber, 0));
}

#[test]
fn text_and_dots_are_drawn() {
    let blank = || RgbaImage::from_pixel(200, 100, WHITE);
    let marks = |item| one((200, 100), item).draw(blank()).unwrap().pixels().filter(|p| **p != WHITE).count();
    let text = |turns| Item::Text {
        at: p(100.0, 50.0),
        text: "Apertiph".into(),
        size: 20.0,
        colour: Colour::BLACK,
        turns,
    };
    assert!(marks(text(0)) > 100);
    assert!(marks(text(1)) > 100);
    assert!(marks(Item::Draw { points: vec![p(50.0, 50.0)], pen: PEN }) > 20);
}

/// Over the edge between two pieces, and where only the second one is.
#[test]
fn a_wide_picture_is_drawn_in_pieces() {
    let line = Outline::Line(p(4000.0, 10.0), p(4990.0, 10.0));
    let out = one((5000, 20), Item::Shape { outline: line, pen: PEN })
        .draw(RgbaImage::from_pixel(5000, 20, WHITE))
        .unwrap();
    assert!((4000..4990).all(|x| *out.get_pixel(x, 10) == Rgba([0xff, 0xb0, 0, 255])));
    assert!((0..3990).all(|x| *out.get_pixel(x, 10) == WHITE));
}

#[test]
fn another_size_is_refused() {
    assert!(matches!(Edits::new((4, 3)).draw(picture(3, 4)), Err(Error::OtherSize)));
}

/// Turning the edits, then drawing them on the turned picture, is the same as turning the
/// finished one: also another program's SVG, and with a crop.
#[test]
fn edits_turn_with_the_picture() {
    let mut e = Edits::new((120, 80));
    e.crop = Some(Area { x: 5, y: 10, w: 100, h: 60 });
    e.items = vec![
        Item::Hide { area: r(10.0, 20.0, 30.0, 12.0), cover: Cover::Solid(Colour::BLACK) },
        Item::Shape { outline: Outline::Box(r(50.0, 30.0, 20.0, 10.0)), pen: PEN },
        Item::Shape { outline: Outline::Line(p(20.0, 50.0), p(60.0, 50.0)), pen: PEN },
        Item::Other(r##"<rect x="80" y="20" width="10" height="30" fill="#0000ff"/>"##.into()),
    ];
    let img = picture(120, 80);
    let want = e.draw(img.clone()).unwrap();
    for q in 1..4 {
        let img = turned(&img, q);
        let mut t = e.clone();
        t.turn(q, (0, 0));
        let (got, want) = (t.draw(img).unwrap(), turned(&want, q));
        assert_eq!(got.dimensions(), want.dimensions());
        let far = |a: &Rgba<u8>, b: &Rgba<u8>| (0..4).any(|i| a[i].abs_diff(b[i]) > 3);
        assert_eq!(got.pixels().zip(want.pixels()).filter(|(a, b)| far(a, b)).count(), 0, "{q} turns");
        t.turn(4 - q, (0, 0));
        assert_eq!((&t.items[..3], t.crop, t.size), (&e.items[..3], e.crop, e.size));
    }
}

/// A turned JPEG that lost a strip: what was hidden is still where its pixels went.
#[test]
fn a_trimmed_turn_moves_the_edits() {
    // 100 x 50, turned right, would be 50 x 100; 2 pixels were lost at the left.
    let mut e = one((100, 50), Item::Hide { area: r(10.0, 20.0, 5.0, 6.0), cover: Cover::Blur(8.0) });
    e.turn(1, (2, 0));
    assert_eq!(e.items, [Item::Hide { area: r(22.0, 10.0, 6.0, 5.0), cover: Cover::Blur(8.0) }]);
    assert_eq!(e.size, (48, 100));
}

/// A crop to what a trimmed turn lost doesn't become all of the picture.
#[test]
fn a_crop_that_was_trimmed_away_shows_nothing_more() {
    // Turned right, the bottom 5 of 50 pixels are the left ones, which are lost.
    let mut e = Edits::new((100, 50));
    e.crop = Some(Area { x: 10, y: 46, w: 30, h: 4 });
    e.turn(1, (5, 0));
    assert_eq!((e.size, e.crop), ((45, 100), Some(Area { x: 0, y: 10, w: 1, h: 30 })));
}

/// What is cropped away or hidden leaves nothing in the finished picture: it comes out the same,
/// bit for bit, whatever was there.
#[test]
fn nothing_of_what_is_taken_away_is_left() {
    let size = (200, 150);
    let crop = Area { x: 40, y: 30, w: 100, h: 80 };
    let mut e = Edits::new(size);
    e.crop = Some(crop);
    e.items = vec![
        // Over the crop's edge, where the blur takes in what is around it; and one all outside.
        Item::Hide { area: r(20.0, 20.0, 60.0, 40.0), cover: Cover::Blur(12.0) },
        Item::Hide { area: r(100.0, 60.0, 60.0, 30.0), cover: Cover::Solid(Colour::BLACK) },
        Item::Hide { area: r(150.0, 120.0, 30.0, 20.0), cover: Cover::Blur(8.0) },
        Item::Shape { outline: Outline::Line(p(0.0, 0.0), p(200.0, 150.0)), pen: PEN },
    ];
    let one = picture(size.0, size.1);
    let mut other = one.clone();
    for (x, y, pixel) in other.enumerate_pixels_mut() {
        let is_kept = (40..140).contains(&x) && (30..110).contains(&y);
        let is_covered = (100..160).contains(&x) && (60..90).contains(&y);
        if !is_kept || is_covered {
            *pixel = Rgba([255 - pixel[0], 255 - pixel[1], x as u8, 255]);
        }
    }
    let d = crate::testutil::TempDir::new("edits-left");
    for name in ["a.png", "a.jpg", "a.webp"] {
        let saved = |img: &RgbaImage| {
            save(&e.draw(img.clone()).unwrap(), &d.path().join(name)).unwrap();
            std::fs::read(d.path().join(name)).unwrap()
        };
        assert!(saved(&one) == saved(&other), "{name}");
    }
}

#[test]
fn steps_back_and_forward() {
    let (a, b) = (Edits::new((4, 3)), one((4, 3), Item::Other("<g/>".into())));
    let mut h = History::new(a.clone());
    assert!(!h.undo() && !h.redo());
    h.change(b.clone());
    h.change(b.clone()); // no change, no step
    assert!(h.undo());
    assert_eq!(h.now(), &a);
    assert!(!h.undo());
    assert!(h.redo());
    assert_eq!(h.now(), &b);
    h.amend(a.clone());
    assert!(h.can_undo() && !h.can_redo());
    h.undo();
    h.change(Edits { crop: Some(Area { x: 0, y: 0, w: 1, h: 1 }), ..a.clone() });
    assert!(!h.redo()); // another way was taken
}

/// Strong enough to be made on a smaller picture: still even, still only inside the area.
#[test]
fn a_strong_blur_is_as_even() {
    let img = RgbaImage::from_fn(600, 500, |x, _| if x / 8 % 2 == 0 { WHITE } else { Rgba([0, 0, 0, 255]) });
    let area = r(101.0, 90.0, 401.0, 300.0);
    let out = one((600, 500), Item::Hide { area, cover: Cover::blur_for(area) }).draw(img.clone()).unwrap();
    for (x, y, px) in out.enumerate_pixels() {
        if (101..502).contains(&x) && (90..390).contains(&y) {
            assert!((118..138).contains(&px[0]) && px[3] == 255, "{x},{y}: {px:?}");
        } else {
            assert_eq!(px, img.get_pixel(x, y));
        }
    }
}

#[test]
fn saved_by_its_ending_without_what_was_see_through() {
    let d = crate::testutil::TempDir::new("edits-save");
    let mut img = picture(30, 20);
    img.put_pixel(3, 3, Rgba([200, 0, 0, 0]));
    for name in ["a.png", "a.webp", "a.JPG"] {
        let to = d.path().join(name);
        std::fs::write(&to, "older").unwrap();
        save(&img, &to).unwrap();
        let back = image::ImageReader::open(&to).unwrap().with_guessed_format().unwrap().decode().unwrap();
        assert_eq!((back.width(), back.height()), (30, 20), "{name}");
        if name != "a.JPG" {
            assert_eq!(back.into_rgba8(), img, "{name}");
        }
    }
    let clear = RgbaImage::from_pixel(16, 16, Rgba([200, 0, 0, 0]));
    save(&clear, &d.path().join("b.jpg")).unwrap();
    let back = image::open(d.path().join("b.jpg")).unwrap().into_rgb8();
    assert!(back.pixels().all(|p| p.0.iter().all(|c| *c > 250)));
    assert!(save(&img, &d.path().join("a.txt")).is_err());
}

#[test]
fn the_topmost_item_is_found() {
    let mut e = Edits::new((400, 300));
    let cover = |area| Item::Hide { area, cover: Cover::Solid(Colour::BLACK) };
    let shape = |outline| Item::Shape { outline, pen: PEN };
    e.items = vec![
        Item::Arrow { from: p(0.0, 100.0), to: p(100.0, 0.0), pen: PEN },
        cover(r(10.0, 10.0, 100.0, 100.0)),
        cover(r(20.0, 20.0, 60.0, 60.0)),
        shape(Outline::Box(r(200.0, 100.0, 100.0, 100.0))),
        shape(Outline::Ellipse(r(210.0, 110.0, 80.0, 40.0))),
        Item::Draw { points: vec![p(350.0, 250.0)], pen: PEN },
        Item::Other("<g/>".into()),
        Item::Text { at: p(20.0, 250.0), text: "Hej".into(), size: 40.0, colour: Colour::BLUE, turns: 0 },
    ];
    assert_eq!(e.item_at(p(50.0, 52.0), 2.0), Some(0), "the arrow lies on the covers");
    assert_eq!(e.item_at(p(30.0, 30.0), 2.0), Some(2));
    assert_eq!(e.item_at(p(105.0, 105.0), 2.0), Some(1));
    assert_eq!(e.item_at(p(204.0, 180.0), 2.0), Some(3), "a box by its line");
    assert_eq!(e.item_at(p(250.0, 130.0), 2.0), None, "not by what is in it");
    assert_eq!(e.item_at(p(250.0, 108.0), 2.0), Some(4));
    assert_eq!(e.item_at(p(352.0, 252.0), 2.0), Some(5));
    assert_eq!(e.item_at(p(30.0, 235.0), 2.0), Some(7));
    assert_eq!(e.item_at(p(30.0, 285.0), 2.0), None);
}

#[test]
fn items_are_sized_and_moved_within_the_picture() {
    let size = (100, 50);
    let cover = Item::Hide { area: r(0.0, 10.0, 31.0, 40.0), cover: Cover::Blur(10.0) };
    let area = |i: Item| i.bounds().unwrap();
    assert_eq!(area(cover.moved(500.0, -500.0, size)), r(69.0, 0.0, 31.0, 40.0));
    assert_eq!(area(cover.moved(1.4, 0.0, size)).x, 1.0);
    let sized = cover.with_handle(3, p(180.0, 30.4), false, size);
    assert_eq!(sized, Item::Hide { area: r(0.0, 10.0, 100.0, 20.0), cover: Cover::Blur(8.0) });
    assert_eq!(area(cover.with_handle(0, p(-9.0, 0.0), false, size)), r(0.0, 0.0, 31.0, 50.0));
    // Even: a square as large as there is room for; a line level, upright or halfway.
    assert_eq!(area(cover.with_handle(3, p(90.0, 20.0), true, size)), r(0.0, 10.0, 40.0, 40.0));
    let arrow = Item::Arrow { from: p(10.0, 10.0), to: p(50.0, 14.0), pen: PEN };
    let even = arrow.with_handle(1, p(60.0, 13.0), true, size);
    assert_eq!(even, Item::Arrow { from: p(10.0, 10.0), to: p(60.0, 10.0), pen: PEN });
    let turned = arrow.with_handle(0, p(90.0, 40.0), false, size);
    assert_eq!(turned, Item::Arrow { from: p(90.0, 40.0), to: p(50.0, 14.0), pen: PEN });
    // The middle stays in the picture.
    assert_eq!(area(arrow.moved(-500.0, 0.0, size)), r(-20.0, 10.0, 40.0, 4.0));
    let text =
        Item::Text { at: p(5.0, 40.0), text: "Hej".into(), size: 20.0, colour: Colour::BLUE, turns: 0 };
    assert!(matches!(text.moved(3.0, -2.0, size), Item::Text { at, .. } if at == p(8.0, 38.0)));
}

/// Another program's drawing, or a damaged one, may not end Apertiph by how deep it goes; and one that is
/// turned many times can still be read.
#[test]
fn things_inside_one_another_have_a_limit() {
    let nested = |n: usize| {
        let other = Item::Other(format!("{}{}", "<g>".repeat(n), "</g>".repeat(n)));
        Edits::from_svg(&one((40, 30), other).to_svg(None))
    };
    for n in [1000, 20_000, 200_000] {
        let error = nested(n).unwrap_err();
        assert_eq!(error.to_string(), t!("edits.unreadable", error = t!("edits.too_nested")), "{n}");
    }
    let mut edits = nested(900).unwrap();
    for _ in 0..40 {
        edits.turn(1, (0, 0));
    }
    assert_eq!(Edits::from_svg(&edits.to_svg(None)).unwrap(), edits);
}
