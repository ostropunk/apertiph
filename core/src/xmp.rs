//! XMP sidecars (`IMG_1234.CR2.xmp`, darktable's and digiKam's naming): a picture's rating and
//! tags where other programs read them. Written only when asked (a setting), since it writes into
//! the user's folders. A sidecar that is there already keeps everything else in it (darktable's
//! history, for one): only the rating and the tags (`xmp:Rating`, `dc:subject`) are replaced.
//! No GTK here.

use std::path::{Path, PathBuf};

use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use quick_xml::{Reader, Writer};

pub fn sidecar_path(picture: &Path) -> PathBuf {
    let mut name = picture.as_os_str().to_owned();
    name.push(".xmp");
    PathBuf::from(name)
}

/// What a new sidecar starts as.
const EMPTY_SIDECAR: &str = r#"<?xpacket begin="﻿" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Apertiph">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/">
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>
"#;

const XMP_NAMESPACE: &str = "http://ns.adobe.com/xap/1.0/";
const DC_NAMESPACE: &str = "http://purl.org/dc/elements/1.1/";

/// Writes the rating and tags into the picture's sidecar. For a picture with neither, no sidecar is made,
/// and one that is there loses its old rating and tags. (The caller holds [`crate::fsx::change_files`].)
pub fn update_sidecar(picture: &Path, rating: u8, tags: &[String]) -> std::io::Result<()> {
    let path = sidecar_path(picture);
    let old_xml = match std::fs::read_to_string(&path) {
        Ok(xml) => Some(xml),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if old_xml.is_none() && rating == 0 && tags.is_empty() {
        return Ok(());
    }
    let new_xml = with_marks(old_xml.as_deref().unwrap_or(EMPTY_SIDECAR), rating, tags)
        .map_err(|e| std::io::Error::other(format!("{}: {e}", path.display())))?;
    if old_xml.as_deref() == Some(new_xml.as_str()) {
        return Ok(());
    }
    crate::fsx::write_atomic(&path, new_xml.as_bytes())
}

fn is_name(name: &[u8], expected: &[u8]) -> bool {
    name == expected
}

/// The sidecar with this rating and these tags, and everything else as it was.
fn with_marks(xml: &str, rating: u8, tags: &[String]) -> Result<String, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    let mut writer = Writer::new(Vec::new());
    let mut is_first_description = true; // the first rdf:Description gets our rating and tags
    let mut description_depth = 0usize; // how deep we are in one of the picture's rdf:Descriptions; 0: outside (others can be nested in it)
    let mut skipped_depth = 0usize; // how deep we are in an element that is left out; 0: outside
    loop {
        let event = reader.read_event()?;
        if skipped_depth > 0 {
            match event {
                Event::Start(_) => skipped_depth += 1,
                Event::End(_) => skipped_depth -= 1,
                Event::Eof => break,
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(tag)
                if description_depth == 0 && is_name(tag.name().as_ref(), b"rdf:Description") =>
            {
                writer.write_event(Event::Start(description_start_tag(
                    &tag,
                    is_first_description.then_some(rating),
                )?))?;
                description_depth = 1;
            }
            Event::Empty(tag)
                if description_depth == 0 && is_name(tag.name().as_ref(), b"rdf:Description") =>
            {
                let start_tag = description_start_tag(&tag, is_first_description.then_some(rating))?;
                let end_tag = BytesEnd::new("rdf:Description");
                writer.write_event(Event::Start(start_tag))?;
                if is_first_description {
                    write_tags(&mut writer, tags)?;
                    is_first_description = false;
                }
                writer.write_event(Event::End(end_tag))?;
            }
            // The old rating and tags are left out of every Description. The new ones are written once.
            Event::Start(tag)
                if description_depth == 1 && matches!(tag.name().as_ref(), b"xmp:Rating" | b"dc:subject") =>
            {
                skipped_depth = 1;
            }
            Event::Empty(tag)
                if description_depth == 1 && matches!(tag.name().as_ref(), b"xmp:Rating" | b"dc:subject") => {
            }
            Event::Start(tag) => {
                if description_depth > 0 {
                    description_depth += 1;
                }
                writer.write_event(Event::Start(tag))?;
            }
            Event::End(tag) => {
                if description_depth == 1 && is_name(tag.name().as_ref(), b"rdf:Description") {
                    if is_first_description {
                        write_tags(&mut writer, tags)?;
                        is_first_description = false;
                    }
                    description_depth = 0;
                } else {
                    description_depth = description_depth.saturating_sub(1);
                }
                writer.write_event(Event::End(tag))?;
            }
            Event::Eof => break,
            event => writer.write_event(event)?,
        }
    }
    Ok(String::from_utf8_lossy(&writer.into_inner()).into_owned())
}

/// An rdf:Description's start tag with its old rating taken out. With a `rating` (only the first
/// Description gets one), that is put in, and the namespaces that the rating and the tags need are
/// declared.
fn description_start_tag(
    tag: &BytesStart,
    rating: Option<u8>,
) -> Result<BytesStart<'static>, quick_xml::Error> {
    let mut new_tag = BytesStart::new("rdf:Description");
    let mut has_xmp_namespace = false;
    let mut has_dc_namespace = false;
    for attribute in tag.attributes() {
        let attribute = attribute.map_err(quick_xml::Error::InvalidAttr)?;
        match attribute.key.as_ref() {
            b"xmp:Rating" => continue,
            b"xmlns:xmp" => has_xmp_namespace = true,
            b"xmlns:dc" => has_dc_namespace = true,
            _ => {}
        }
        new_tag.push_attribute(attribute);
    }
    if let Some(rating) = rating {
        if !has_xmp_namespace {
            new_tag.push_attribute(("xmlns:xmp", XMP_NAMESPACE));
        }
        if !has_dc_namespace {
            new_tag.push_attribute(("xmlns:dc", DC_NAMESPACE));
        }
        new_tag.push_attribute(("xmp:Rating", rating.min(5).to_string().as_str()));
    }
    Ok(new_tag.into_owned())
}

/// Writes `<dc:subject><rdf:Bag><rdf:li>tag</rdf:li>…</rdf:Bag></dc:subject>`; without tags, nothing.
fn write_tags(writer: &mut Writer<Vec<u8>>, tags: &[String]) -> std::io::Result<()> {
    if tags.is_empty() {
        return Ok(());
    }
    writer.write_event(Event::Start(BytesStart::new("dc:subject")))?;
    writer.write_event(Event::Start(BytesStart::new("rdf:Bag")))?;
    for tag in tags {
        writer.write_event(Event::Start(BytesStart::new("rdf:li")))?;
        writer.write_event(Event::Text(BytesText::new(tag)))?;
        writer.write_event(Event::End(BytesEnd::new("rdf:li")))?;
    }
    writer.write_event(Event::End(BytesEnd::new("rdf:Bag")))?;
    writer.write_event(Event::End(BytesEnd::new("dc:subject")))
}

/// The rating and the tags in a sidecar.
#[cfg(test)]
fn read_marks(xml: &str) -> (Option<u8>, Vec<String>) {
    let mut reader = Reader::from_str(xml);
    let (mut rating, mut tags, mut is_in_list_item) = (None, vec![], false);
    loop {
        match reader.read_event().unwrap() {
            Event::Start(tag) | Event::Empty(tag) if tag.name().as_ref() == b"rdf:Description" => {
                for attribute in tag.attributes().flatten() {
                    if attribute.key.as_ref() == b"xmp:Rating" {
                        rating = String::from_utf8_lossy(&attribute.value).parse().ok();
                    }
                }
            }
            Event::Start(tag) if tag.name().as_ref() == b"rdf:li" => {
                is_in_list_item = true;
                tags.push(String::new());
            }
            Event::End(tag) if tag.name().as_ref() == b"rdf:li" => is_in_list_item = false,
            Event::Text(text) if is_in_list_item => {
                tags.last_mut().unwrap().push_str(&text.decode().unwrap())
            }
            // &amp; and the like come apart from the text.
            Event::GeneralRef(reference) if is_in_list_item => {
                let entity_name = reference.decode().unwrap();
                let character = quick_xml::escape::resolve_predefined_entity(&entity_name).unwrap_or("?");
                tags.last_mut().unwrap().push_str(character);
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
        let temp_dir = TempDir::new("xmp");
        let picture = temp_dir.path().join("IMG_1.CR2");
        update_sidecar(&picture, 0, &[]).unwrap();
        assert!(!sidecar_path(&picture).exists(), "nothing to say: no sidecar");
        update_sidecar(&picture, 3, &["Cat".into(), "R&D <1>".into()]).unwrap();
        let xml = std::fs::read_to_string(sidecar_path(&picture)).unwrap();
        assert_eq!(read_marks(&xml), (Some(3), vec!["Cat".to_string(), "R&D <1>".to_string()]));
        assert!(xml.contains("R&amp;D &lt;1&gt;"), "{xml}");
        // Other programs read it (exiftool here, when it's there).
        if let Ok(output) = std::process::Command::new("exiftool")
            .args(["-s", "-Rating", "-Subject"])
            .arg(sidecar_path(&picture))
            .output()
        {
            let output_text = String::from_utf8_lossy(&output.stdout);
            eprintln!("{output_text}");
            assert!(output_text.contains(": 3") && output_text.contains("Cat, R&D <1>"), "{output_text}");
        }
        update_sidecar(&picture, 5, &["Dog".into()]).unwrap();
        assert_eq!(
            read_marks(&std::fs::read_to_string(sidecar_path(&picture)).unwrap()),
            (Some(5), vec!["Dog".to_string()])
        );
        update_sidecar(&picture, 0, &[]).unwrap();
        assert_eq!(read_marks(&std::fs::read_to_string(sidecar_path(&picture)).unwrap()), (Some(0), vec![]));
    }

    /// darktable's sidecars: its own data stays.
    #[test]
    fn darktable_sidecar_keeps_its_history() {
        let darktable_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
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
        let new_xml = with_marks(darktable_xml, 4, &["new".into()]).unwrap();
        assert_eq!(read_marks(&new_xml), (Some(4), vec!["new".to_string()]));
        for kept_text in [
            r#"darktable:history_end="2""#,
            r#"darktable:operation="exposure""#,
            r#"darktable:operation="filmicrgb""#,
            "XMP Core 4.4.0-Exiv2",
        ] {
            assert!(new_xml.contains(kept_text), "lost {kept_text}:\n{new_xml}");
        }
        assert!(!new_xml.contains(">old<"), "{new_xml}");
        assert_eq!(new_xml.matches("xmp:Rating").count(), 1, "{new_xml}");
    }

    /// Lightroom's: a Look has a Description of its own, with a name and tags that aren't the picture's.
    #[test]
    fn a_nested_description_is_left_alone() {
        let look_xml = r#"<crs:Look><rdf:Description crs:Name="Vivid" xmp:Rating="1"><crs:Group><rdf:Alt><rdf:li>Profiles</rdf:li></rdf:Alt></crs:Group><dc:subject><rdf:Bag><rdf:li>of the look</rdf:li></rdf:Bag></dc:subject></rdf:Description></crs:Look><crs:Other><rdf:Description crs:Name="Empty"/></crs:Other>"#;
        let old_xml = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" xmp:Rating="2">{look_xml}<dc:subject><rdf:Bag><rdf:li>old</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let new_xml = with_marks(&old_xml, 5, &["new".into()]).unwrap();
        assert!(new_xml.contains(look_xml), "{new_xml}");
        assert!(!new_xml.contains(">old<"), "{new_xml}");
        let after_look = new_xml.split(look_xml).nth(1).unwrap();
        assert!(
            after_look.contains("<rdf:li>new</rdf:li>") && new_xml.contains(r#"xmp:Rating="5""#),
            "{new_xml}"
        );
    }

    /// exiftool's style: the rating as an element, an empty Description elsewhere.
    #[test]
    fn rating_as_element_and_empty_description() {
        let old_xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/"><xmp:Rating>2</xmp:Rating><xmp:Label>Red</xmp:Label></rdf:Description>
<rdf:Description rdf:about="" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Make="Canon"/>
</rdf:RDF></x:xmpmeta>"#;
        let new_xml = with_marks(old_xml, 5, &["a".into()]).unwrap();
        assert_eq!(read_marks(&new_xml), (Some(5), vec!["a".to_string()]));
        assert!(
            new_xml.contains("<xmp:Label>Red</xmp:Label>") && new_xml.contains(r#"tiff:Make="Canon""#),
            "{new_xml}"
        );
        assert!(!new_xml.contains("<xmp:Rating>"), "{new_xml}");
    }
}
