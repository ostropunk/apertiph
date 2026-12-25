//! XMP sidecars (`IMG_1234.CR2.xmp`, darktable's and digiKam's naming): a picture's rating and
//! tags where other programs read them. Written only when asked (a setting), since it writes into
//! the user's folders. A sidecar that is there already keeps everything else in it (darktable's
//! history, for one): only the rating and the tags (`xmp:Rating`, `dc:subject`) are replaced.
//! No GTK here.

use std::io;
use std::path::{Path, PathBuf};

use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};

use crate::fsx::{self, Moved};

pub fn sidecar(picture: &Path) -> PathBuf {
    let mut name = picture.as_os_str().to_owned();
    name.push(".xmp");
    PathBuf::from(name)
}

/// Moves a picture (see [`fsx::move_file`]), its sidecar with it. An error means that nothing
/// changed; so does another sidecar that has the new name.
pub fn move_picture(from: &Path, to: &Path) -> io::Result<Moved> {
    // The sidecar is copied first and its original goes last: stopped in the middle, or with a
    // picture that can't go, there is one too many.
    let copied = copy_sidecar(from, to)?;
    let moved = fsx::move_file(from, to);
    match &moved {
        Ok(Moved::Whole) if copied != Copied::None => {
            let _ = fsx::remove_duplicate(&sidecar(from), &sidecar(to));
        }
        Err(_) if copied == Copied::Now => {
            let _ = fsx::remove_duplicate(&sidecar(to), &sidecar(from));
        }
        _ => {}
    }
    moved
}

/// Copies a picture (see [`fsx::copy_new`]), its sidecar with it.
pub fn copy_picture(from: &Path, to: &Path) -> io::Result<()> {
    let copied = copy_sidecar(from, to)?;
    let done = fsx::copy_new(from, to);
    if done.is_err() && copied == Copied::Now {
        let _ = fsx::remove_duplicate(&sidecar(to), &sidecar(from));
    }
    done
}

#[derive(PartialEq)]
enum Copied {
    /// The picture has no sidecar.
    None,
    Now,
    /// The very same one was there.
    Before,
}

fn copy_sidecar(from: &Path, to: &Path) -> io::Result<Copied> {
    let (from, to) = (sidecar(from), sidecar(to));
    if !from.is_file() {
        return Ok(Copied::None);
    }
    match fsx::copy_new(&from, &to) {
        Ok(()) => Ok(Copied::Now),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => match fsx::same_contents(&from, &to) {
            Ok(true) => Ok(Copied::Before),
            _ => Err(e),
        },
        Err(e) => Err(e),
    }
}

/// What a new sidecar starts as.
const NEW: &str = r#"<?xpacket begin="﻿" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Snaps">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/">
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>
"#;

const XMP_NS: &str = "http://ns.adobe.com/xap/1.0/";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";

/// Writes the rating and tags into the picture's sidecar. No sidecar is made for a picture with
/// neither; one that is there gets them taken out. (The caller holds [`fsx::change_files`].)
pub fn write(picture: &Path, rating: u8, tags: &[String]) -> std::io::Result<()> {
    let path = sidecar(picture);
    let old = match std::fs::read_to_string(&path) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if old.is_none() && rating == 0 && tags.is_empty() {
        return Ok(());
    }
    let new = update(old.as_deref().unwrap_or(NEW), rating, tags)
        .map_err(|e| std::io::Error::other(format!("{}: {e}", path.display())))?;
    if old.as_deref() == Some(new.as_str()) {
        return Ok(());
    }
    crate::fsx::write_atomic(&path, new.as_bytes(), None)
}

fn is(name: &[u8], local: &[u8]) -> bool {
    name == local
}

/// The sidecar with this rating and these tags, and everything else as it was.
fn update(xml: &str, rating: u8, tags: &[String]) -> Result<String, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    let mut writer = Writer::new(Vec::new());
    let mut first = true; // the first rdf:Description gets ours
    let mut in_desc = 0usize; // depth inside an rdf:Description of the picture (they can be nested)
    let mut skip = 0usize; // depth inside an element being dropped
    loop {
        let ev = reader.read_event()?;
        if skip > 0 {
            match ev {
                Event::Start(_) => skip += 1,
                Event::End(_) => skip -= 1,
                Event::Eof => break,
                _ => {}
            }
            continue;
        }
        match ev {
            Event::Start(e) if in_desc == 0 && is(e.name().as_ref(), b"rdf:Description") => {
                writer.write_event(Event::Start(description(&e, first.then_some(rating))?))?;
                in_desc = 1;
            }
            Event::Empty(e) if in_desc == 0 && is(e.name().as_ref(), b"rdf:Description") => {
                let start = description(&e, first.then_some(rating))?;
                let end = BytesEnd::new("rdf:Description");
                writer.write_event(Event::Start(start))?;
                if first {
                    subject(&mut writer, tags)?;
                    first = false;
                }
                writer.write_event(Event::End(end))?;
            }
            // Theirs in any Description go (ours is written once, below).
            Event::Start(e) if in_desc == 1 && matches!(e.name().as_ref(), b"xmp:Rating" | b"dc:subject") => {
                skip = 1;
            }
            Event::Empty(e) if in_desc == 1 && matches!(e.name().as_ref(), b"xmp:Rating" | b"dc:subject") => {
            }
            Event::Start(e) => {
                if in_desc > 0 {
                    in_desc += 1;
                }
                writer.write_event(Event::Start(e))?;
            }
            Event::End(e) => {
                if in_desc == 1 && is(e.name().as_ref(), b"rdf:Description") {
                    if first {
                        subject(&mut writer, tags)?;
                        first = false;
                    }
                    in_desc = 0;
                } else {
                    in_desc = in_desc.saturating_sub(1);
                }
                writer.write_event(Event::End(e))?;
            }
            Event::Eof => break,
            other => writer.write_event(other)?,
        }
    }
    Ok(String::from_utf8_lossy(&writer.into_inner()).into_owned())
}

/// An rdf:Description's start tag: with `rating` (the first one), without the rating otherwise;
/// the namespaces ours need declared on it.
fn description(e: &BytesStart, rating: Option<u8>) -> Result<BytesStart<'static>, quick_xml::Error> {
    let mut out = BytesStart::new("rdf:Description");
    let mut has_xmp = false;
    let mut has_dc = false;
    for a in e.attributes() {
        let a = a.map_err(quick_xml::Error::InvalidAttr)?;
        match a.key.as_ref() {
            b"xmp:Rating" => continue,
            b"xmlns:xmp" => has_xmp = true,
            b"xmlns:dc" => has_dc = true,
            _ => {}
        }
        out.push_attribute(a);
    }
    if let Some(r) = rating {
        if !has_xmp {
            out.push_attribute(("xmlns:xmp", XMP_NS));
        }
        if !has_dc {
            out.push_attribute(("xmlns:dc", DC_NS));
        }
        out.push_attribute(("xmp:Rating", r.min(5).to_string().as_str()));
    }
    Ok(out.into_owned())
}

/// `<dc:subject><rdf:Bag><rdf:li>tag</rdf:li>…</rdf:Bag></dc:subject>`, nothing for no tags.
fn subject(w: &mut Writer<Vec<u8>>, tags: &[String]) -> std::io::Result<()> {
    if tags.is_empty() {
        return Ok(());
    }
    w.write_event(Event::Start(BytesStart::new("dc:subject")))?;
    w.write_event(Event::Start(BytesStart::new("rdf:Bag")))?;
    for t in tags {
        w.write_event(Event::Start(BytesStart::new("rdf:li")))?;
        w.write_event(Event::Text(BytesText::new(t)))?;
        w.write_event(Event::End(BytesEnd::new("rdf:li")))?;
    }
    w.write_event(Event::End(BytesEnd::new("rdf:Bag")))?;
    w.write_event(Event::End(BytesEnd::new("dc:subject")))
}

/// What a sidecar says (for the tests, and a check by hand).
#[cfg(test)]
fn read(xml: &str) -> (Option<u8>, Vec<String>) {
    let mut reader = Reader::from_str(xml);
    let (mut rating, mut tags, mut in_li) = (None, vec![], false);
    loop {
        match reader.read_event().unwrap() {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"rdf:Description" => {
                for a in e.attributes().flatten() {
                    if a.key.as_ref() == b"xmp:Rating" {
                        rating = String::from_utf8_lossy(&a.value).parse().ok();
                    }
                }
            }
            Event::Start(e) if e.name().as_ref() == b"rdf:li" => {
                in_li = true;
                tags.push(String::new());
            }
            Event::End(e) if e.name().as_ref() == b"rdf:li" => in_li = false,
            Event::Text(t) if in_li => tags.last_mut().unwrap().push_str(&t.decode().unwrap()),
            // &amp; and the like come apart from the text.
            Event::GeneralRef(r) if in_li => {
                let name = r.decode().unwrap();
                let c = quick_xml::escape::resolve_predefined_entity(&name).unwrap_or("?");
                tags.last_mut().unwrap().push_str(c);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    (rating, tags)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn new_sidecar_then_changed_then_emptied() {
        let d = TempDir::new("xmp");
        let pic = d.path().join("IMG_1.CR2");
        write(&pic, 0, &[]).unwrap();
        assert!(!sidecar(&pic).exists(), "nothing to say: no sidecar");
        write(&pic, 3, &["Cat".into(), "R&D <1>".into()]).unwrap();
        let xml = std::fs::read_to_string(sidecar(&pic)).unwrap();
        assert_eq!(read(&xml), (Some(3), vec!["Cat".to_string(), "R&D <1>".to_string()]));
        assert!(xml.contains("R&amp;D &lt;1&gt;"), "{xml}");
        // Other programs read it (exiftool here, when it's there).
        if let Ok(out) = std::process::Command::new("exiftool")
            .args(["-s", "-Rating", "-Subject"])
            .arg(sidecar(&pic))
            .output()
        {
            let out = String::from_utf8_lossy(&out.stdout);
            eprintln!("{out}");
            assert!(out.contains(": 3") && out.contains("Cat, R&D <1>"), "{out}");
        }
        write(&pic, 5, &["Dog".into()]).unwrap();
        assert_eq!(
            read(&std::fs::read_to_string(sidecar(&pic)).unwrap()),
            (Some(5), vec!["Dog".to_string()])
        );
        write(&pic, 0, &[]).unwrap();
        assert_eq!(read(&std::fs::read_to_string(sidecar(&pic)).unwrap()), (Some(0), vec![]));
    }

    /// darktable's sidecars: its own data stays.
    #[test]
    fn darktable_sidecar_keeps_its_history() {
        let dt = r#"<?xml version="1.0" encoding="UTF-8"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="XMP Core 4.4.0-Exiv2">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:darktable="http://darktable.sf.net/"
    xmp:Rating="1"
    darktable:xmp_version="5"
    darktable:history_end="2">
   <dc:subject>
    <rdf:Bag>
     <rdf:li>old</rdf:li>
    </rdf:Bag>
   </dc:subject>
   <darktable:history>
    <rdf:Seq>
     <rdf:li darktable:operation="exposure" darktable:enabled="1"/>
     <rdf:li darktable:operation="filmicrgb" darktable:enabled="1"/>
    </rdf:Seq>
   </darktable:history>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#;
        let out = update(dt, 4, &["new".into()]).unwrap();
        assert_eq!(read(&out), (Some(4), vec!["new".to_string()]));
        for kept in [
            r#"darktable:history_end="2""#,
            r#"darktable:operation="exposure""#,
            r#"darktable:operation="filmicrgb""#,
            "XMP Core 4.4.0-Exiv2",
        ] {
            assert!(out.contains(kept), "lost {kept}:\n{out}");
        }
        assert!(!out.contains(">old<"), "{out}");
        assert_eq!(out.matches("xmp:Rating").count(), 1, "{out}");
    }

    /// Lightroom's: a Look has a Description of its own, with a name and tags that aren't the picture's.
    #[test]
    fn a_nested_description_is_left_alone() {
        let look = r#"<crs:Look><rdf:Description crs:Name="Vivid" xmp:Rating="1"><crs:Group><rdf:Alt><rdf:li>Profiles</rdf:li></rdf:Alt></crs:Group><dc:subject><rdf:Bag><rdf:li>of the look</rdf:li></rdf:Bag></dc:subject></rdf:Description></crs:Look><crs:Other><rdf:Description crs:Name="Empty"/></crs:Other>"#;
        let x = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" xmp:Rating="2">{look}<dc:subject><rdf:Bag><rdf:li>old</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let out = update(&x, 5, &["new".into()]).unwrap();
        assert!(out.contains(look), "{out}");
        assert!(!out.contains(">old<"), "{out}");
        let after = out.split(look).nth(1).unwrap();
        assert!(after.contains("<rdf:li>new</rdf:li>") && out.contains(r#"xmp:Rating="5""#), "{out}");
    }

    /// exiftool's style: the rating as an element, an empty Description elsewhere.
    #[test]
    fn rating_as_element_and_empty_description() {
        let x = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/"><xmp:Rating>2</xmp:Rating><xmp:Label>Red</xmp:Label></rdf:Description>
<rdf:Description rdf:about="" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Make="Canon"/>
</rdf:RDF></x:xmpmeta>"#;
        let out = update(x, 5, &["a".into()]).unwrap();
        assert_eq!(read(&out), (Some(5), vec!["a".to_string()]));
        assert!(out.contains("<xmp:Label>Red</xmp:Label>") && out.contains(r#"tiff:Make="Canon""#), "{out}");
        assert!(!out.contains("<xmp:Rating>"), "{out}");
    }

    /// A picture's sidecar goes where it goes, under its name, and back; never over another one.
    #[test]
    fn a_sidecar_goes_with_its_picture() {
        let d = crate::testutil::TempDir::new("sidecar");
        let p = |n: &str| d.path().join(n);
        let there = || {
            let mut v: Vec<String> =
                std::fs::read_dir(d.path()).unwrap().flatten().map(|e| fsx::name_of(&e.path())).collect();
            v.sort();
            v
        };
        std::fs::write(p("a.cr2"), "picture").unwrap();
        std::fs::write(p("a.cr2.xmp"), "history").unwrap();
        assert!(matches!(move_picture(&p("a.cr2"), &p("b.cr2")), Ok(Moved::Whole)));
        assert_eq!(there(), ["b.cr2", "b.cr2.xmp"]);
        assert_eq!(std::fs::read_to_string(p("b.cr2.xmp")).unwrap(), "history");
        copy_picture(&p("b.cr2"), &p("c.cr2")).unwrap();
        assert_eq!(there(), ["b.cr2", "b.cr2.xmp", "c.cr2", "c.cr2.xmp"]);
        // The picture's name is taken: its sidecar stays too.
        std::fs::remove_file(p("c.cr2.xmp")).unwrap();
        assert!(move_picture(&p("b.cr2"), &p("c.cr2")).is_err());
        assert_eq!(there(), ["b.cr2", "b.cr2.xmp", "c.cr2"]);
        // The sidecar's name is taken by another.
        std::fs::write(p("d.cr2.xmp"), "of another").unwrap();
        assert!(move_picture(&p("b.cr2"), &p("d.cr2")).is_err());
        assert!(copy_picture(&p("b.cr2"), &p("d.cr2")).is_err());
        assert_eq!(there(), ["b.cr2", "b.cr2.xmp", "c.cr2", "d.cr2.xmp"]);
        assert_eq!(std::fs::read_to_string(p("d.cr2.xmp")).unwrap(), "of another");
    }
}
