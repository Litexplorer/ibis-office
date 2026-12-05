// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The EPUB container: the `mimetype`, `META-INF/container.xml`, the package
//! document (the OPF) and the resources its manifest names.
//!
//! An EPUB is a zip whose `mimetype` entry is `application/epub+zip` (or one
//! with a `META-INF/container.xml`). The container names the package document;
//! the package holds the metadata (the Dublin Core elements), the manifest
//! (every resource in the book) and the spine (the order a reading system
//! shows the content documents in). The table of contents (EPUB 2's NCX, EPUB
//! 3's nav document) is read by `nav.rs` from what the manifest names; the
//! fixed layout of the book and its DRM, if any, are read here.

use roxmltree::Node;

use super::nav::{self, NavEntry};
use crate::Error;
use crate::zip::Archive;

/// The entry whose contents say a zip is an EPUB.
const MIMETYPE_PART: &str = "mimetype";
/// The `mimetype` an EPUB holds: `application/epub+zip`.
pub const EPUB_MIMETYPE: &str = "application/epub+zip";
/// The entry that names the package document.
const CONTAINER_XML: &str = "META-INF/container.xml";
/// The entry that lists the encrypted resources of the book.
const ENCRYPTION_XML: &str = "META-INF/encryption.xml";
/// The algorithms that only mangle a font (the IDPF and the Adobe obfuscation):
/// neither is DRM, since a reader undoes them without a key.
const FONT_ALGORITHMS: [&str; 2] = ["http://www.idpf.org/2008/embedding", "http://ns.adobe.com/pdf/enc#RC"];

/// The metadata of a publication: the Dublin Core elements.
///
/// A value is the text of the first element of its name (a second
/// `dc:creator` is not kept); `identifier` is the one the package's
/// `unique-identifier` names when there is one, the first otherwise. An
/// element missing from the package is `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    /// `dc:title`: the title of the publication.
    pub title: Option<String>,
    /// `dc:creator`: the author.
    pub creator: Option<String>,
    /// `dc:language`: the language (a BCP 47 tag such as `ja`).
    pub language: Option<String>,
    /// `dc:publisher`.
    pub publisher: Option<String>,
    /// `dc:identifier`: the publication's unique identifier (an ISBN, a UUID).
    pub identifier: Option<String>,
    /// `dc:date`: the date of publication.
    pub date: Option<String>,
    /// `dc:description`.
    pub description: Option<String>,
}

/// One resource of the book: an `<item>` of the package's manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestItem {
    /// The `id` the spine (and the table of contents) names the item by.
    pub id: String,
    /// The path of the resource relative to the package document, as it is
    /// written (percent-encoded, `./` and `../` unresolved): pass it, with the
    /// book's [`Book::opf_dir`], to [`read_resource`].
    pub href: String,
    /// The media type of the resource (`application/xhtml+xml`,
    /// `image/jpeg`, ...).
    pub media_type: String,
    /// The `properties` of the item, split at spaces (`nav`, `cover-image`,
    /// `svg`, `scripted`, ...): empty for most items.
    pub properties: Vec<String>,
}

/// One content document of the book, in reading order: an `<itemref>` of the
/// package's spine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpineItem {
    /// The `id` of the manifest item this refers to.
    pub idref: String,
    /// Whether the document is part of the main reading order (`linear`, which
    /// is `true` unless the itemref says `linear="no"`).
    pub linear: bool,
    /// The item's `href`, looked up in the manifest (empty when the manifest
    /// has no item of that `id`, which a broken book may do).
    pub href: String,
}

/// An EPUB publication: its package document, read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Book {
    /// The version of the package (`"3.0"` for EPUB 3, `"2.0"` for EPUB 2),
    /// as written.
    pub version: String,
    /// The Dublin Core metadata.
    pub metadata: Metadata,
    /// Every resource of the book, in the order the manifest lists them.
    pub manifest: Vec<ManifestItem>,
    /// The content documents, in reading order (including the ones that are
    /// not in the main reading order: see [`SpineItem::linear`]).
    pub spine: Vec<SpineItem>,
    /// The directory the package document is in, relative to the root of the
    /// archive (`""` when it is at the root, `"OEBPS"` for `OEBPS/content.opf`).
    /// The manifest's `href`s are relative to it.
    pub opf_dir: String,
    /// The table of contents, in the order it is written: the nav document's
    /// when the manifest names one, the NCX's otherwise, empty for a book that
    /// has neither.
    pub nav: Vec<NavEntry>,
    /// Whether the book is fixed layout (`pre-paginated`: every page is drawn
    /// where it is put, as in a PDF), from the package's
    /// `<meta property="rendition:layout">` or from an item's `pre-paginated`
    /// property.
    pub fixed_layout: bool,
    /// Why the book cannot be read without its DRM, in a short English phrase
    /// (`"content is encrypted (ADEPT)"`): `None` for a book that is not
    /// encrypted, or whose `META-INF/encryption.xml` only obfuscates fonts.
    pub drm: Option<String>,
}

/// Whether `data` is an EPUB: a zip whose `mimetype` is
/// [`EPUB_MIMETYPE`], or one that has a `META-INF/container.xml`.
pub fn is_epub(data: &[u8]) -> bool {
    if !data.starts_with(b"PK") {
        return false;
    }
    let Ok(archive) = Archive::new(data) else { return false };
    let mimetype = archive.read(MIMETYPE_PART).ok().flatten();
    mimetype.is_some_and(|m| m.starts_with(EPUB_MIMETYPE.as_bytes())) || archive.contains(CONTAINER_XML)
}

/// Read an EPUB: the package document `META-INF/container.xml` names, its
/// metadata, its manifest and its spine, the table of contents its manifest
/// names, and whether the book is fixed layout and encrypted.
///
/// A book whose package document is missing or cannot be read is an error; a
/// manifest or a spine that is missing altogether is not (the book is returned
/// with the lists empty).
pub fn parse(data: &[u8]) -> Result<Book, Error> {
    let archive = Archive::new(data)?;
    let opf_name = package_name(&archive)?;
    let opf = archive.read(&opf_name)?.ok_or_else(|| Error::new(format!("{opf_name} がありません")))?; // i18n-ok（読めない EPUB の理由）
    let doc = xml_of(&opf_name, &opf)?;
    let package = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "package").ok_or_else(|| Error::new(format!("{opf_name} に package 要素がありません")))?; // i18n-ok（読めない EPUB の理由）

    let opf_dir = opf_name.rsplit_once('/').map_or("", |(dir, _)| dir).to_string();
    let metadata = read_metadata(package);
    let manifest = read_manifest(package);
    let spine = read_spine(package, &manifest);
    let nav = nav::read_toc(&archive, package, &manifest, &opf_dir);
    let fixed_layout = is_fixed_layout(package, &manifest);
    let drm = drm_of(&archive);
    // The attributes above are unprefixed in the package document; the namespace they are in is not checked.
    Ok(Book { version: package.attribute("version").unwrap_or_default().to_string(), metadata, manifest, spine, opf_dir, nav, fixed_layout, drm })
}

/// The bytes of the resource `href` names, `href` being relative to the
/// package document in `opf_dir` (as [`Book::opf_dir`] gives it): the entry of
/// `data` the manifest item points at.
///
/// `href` may be percent-encoded and may start with `./` or climb with `../`;
/// a fragment (`#id`) is dropped.
pub fn read_resource(data: &[u8], opf_dir: &str, href: &str) -> Result<Vec<u8>, Error> {
    let archive = Archive::new(data)?;
    let href = href.split('#').next().unwrap_or(href);
    let name = resolve(opf_dir, href);
    if name.is_empty() {
        return Err(Error::new("リソースの場所がありません")); // i18n-ok（読めない EPUB の理由）
    }
    archive.read(&name)?.ok_or_else(|| Error::new(format!("{name} がありません"))) // i18n-ok（読めない EPUB の理由）
}

/// The entry name `href` names: `opf_dir` joined with `href` (unless `href`
/// starts with `/`, which counts from the root of the archive), its `.` and
/// `..` resolved and each segment percent-decoded.
pub(crate) fn resolve(opf_dir: &str, href: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    if !href.starts_with('/') {
        segments.extend(opf_dir.split('/'));
    }
    segments.extend(href.trim_start_matches('/').split('/'));
    let mut parts: Vec<String> = Vec::with_capacity(segments.len());
    for segment in segments {
        let name = percent_encoding::percent_decode_str(segment).decode_utf8_lossy();
        match name.as_ref() {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name.to_string()),
        }
    }
    parts.join("/")
}

/// The entry name of the package document, as `META-INF/container.xml` names it.
fn package_name(archive: &Archive<'_>) -> Result<String, Error> {
    let container = archive.read(CONTAINER_XML)?.ok_or_else(|| Error::new("EPUB ではありません（META-INF/container.xml がありません）"))?; // i18n-ok（読めない EPUB の理由）
    let doc = xml_of(CONTAINER_XML, &container)?;
    let full_path = doc
        .descendants()
        .filter(Node::is_element)
        .find(|n| n.tag_name().name() == "rootfile")
        .and_then(|n| n.attribute("full-path"))
        .ok_or_else(|| Error::new("META-INF/container.xml に OPF の場所がありません"))?; // i18n-ok（読めない EPUB の理由）
    let name = resolve("", full_path);
    if name.is_empty() {
        return Err(Error::new("META-INF/container.xml の OPF の場所が空です")); // i18n-ok（読めない EPUB の理由）
    }
    Ok(name)
}

/// The text of an XML part of the archive, parsed.
pub(crate) fn xml_of<'a>(part: &str, bytes: &'a [u8]) -> Result<roxmltree::Document<'a>, Error> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| Error::new(format!("{part} が UTF-8 ではありません")))?; // i18n-ok（読めない EPUB の理由）
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    roxmltree::Document::parse_with_options(text, options).map_err(|e| Error::xml(part, e))
}

/// Keep `value` as the first of its element: a second element of the same name
/// does not replace it.
fn first(field: &mut Option<String>, value: String) {
    field.get_or_insert(value);
}

/// The child element of `node` named `name`.
pub(crate) fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|c| c.is_element() && c.tag_name().name() == name)
}

/// The `<metadata>` of the package: the Dublin Core elements, by local name
/// (their namespace is not checked: EPUB 2 inlines them, EPUB 3 puts them in
/// `http://purl.org/dc/elements/1.1/`).
fn read_metadata(package: Node<'_, '_>) -> Metadata {
    let mut metadata = Metadata::default();
    let Some(metadata_element) = child(package, "metadata") else { return metadata };
    let mut identifiers: Vec<(Option<String>, String)> = Vec::new();
    for element in metadata_element.children().filter(Node::is_element) {
        // The text of the element and of what it holds: a title may keep a ruby or a break inside.
        // Only the text nodes are taken: an element's own `text()` is its first text child's, which
        // `descendants()` yields again (the node itself is the first of them), so taking both doubles it.
        let value = element.descendants().filter(Node::is_text).filter_map(|n| n.text()).collect::<String>();
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        let value = value.to_string();
        match element.tag_name().name() {
            "title" => first(&mut metadata.title, value),
            "creator" => first(&mut metadata.creator, value),
            "language" => first(&mut metadata.language, value),
            "publisher" => first(&mut metadata.publisher, value),
            "date" => first(&mut metadata.date, value),
            "description" => first(&mut metadata.description, value),
            "identifier" => identifiers.push((element.attribute("id").map(str::to_string), value)),
            // `meta`, `dc:subject` and the rest are not read here.
            _ => {}
        }
    }
    let unique = package.attribute("unique-identifier");
    metadata.identifier = unique.and_then(|u| identifiers.iter().find(|(id, _)| id.as_deref() == Some(u))).or_else(|| identifiers.first()).map(|(_, value)| value.clone());
    metadata
}

/// The `<manifest>` of the package: every resource of the book.
fn read_manifest(package: Node<'_, '_>) -> Vec<ManifestItem> {
    let Some(manifest) = child(package, "manifest") else { return Vec::new() };
    manifest
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "item")
        .map(|item| ManifestItem {
            id: item.attribute("id").unwrap_or_default().to_string(),
            href: item.attribute("href").unwrap_or_default().to_string(),
            media_type: item.attribute("media-type").unwrap_or_default().to_string(),
            properties: item.attribute("properties").unwrap_or_default().split_ascii_whitespace().map(str::to_string).collect(),
        })
        .collect()
}

/// The `<spine>` of the package: the content documents, in reading order, each
/// with the `href` of the manifest item it names.
fn read_spine(package: Node<'_, '_>, manifest: &[ManifestItem]) -> Vec<SpineItem> {
    let Some(spine) = child(package, "spine") else { return Vec::new() };
    spine
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "itemref")
        .map(|itemref| {
            let idref = itemref.attribute("idref").unwrap_or_default().to_string();
            let href = manifest.iter().find(|item| item.id == idref).map(|item| item.href.clone()).unwrap_or_default();
            SpineItem { idref, linear: itemref.attribute("linear").is_none_or(|linear| !linear.trim().eq_ignore_ascii_case("no")), href }
        })
        .collect()
}

/// Whether the book is fixed layout: EPUB 3 says so in the metadata
/// (`<meta property="rendition:layout">pre-paginated</meta>`), and a rendition
/// may say it of one item instead (`properties="pre-paginated"`).
fn is_fixed_layout(package: Node<'_, '_>, manifest: &[ManifestItem]) -> bool {
    let in_metadata = child(package, "metadata")
        .into_iter()
        .flat_map(|metadata| metadata.children())
        .filter(|n| n.is_element() && n.tag_name().name() == "meta")
        .any(|meta| {
            meta.attribute("property") == Some("rendition:layout")
                && meta.descendants().filter(Node::is_text).filter_map(|n| n.text()).collect::<String>().trim().eq_ignore_ascii_case("pre-paginated")
        });
    in_metadata || manifest.iter().any(|item| item.properties.iter().any(|property| property.as_str() == "pre-paginated"))
}

/// Why the book is unreadable without its DRM, from `META-INF/encryption.xml`:
/// the first `EncryptionMethod` whose algorithm is not a font obfuscation.
///
/// A book with no such part, or whose part only obfuscates fonts, is not
/// encrypted (`None`); a part that cannot be read is not taken for encryption
/// either (the reader then fails on the content itself).
fn drm_of(archive: &Archive<'_>) -> Option<String> {
    let bytes = archive.read(ENCRYPTION_XML).ok().flatten()?;
    let doc = xml_of(ENCRYPTION_XML, &bytes).ok()?;
    let algorithm = doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "EncryptionMethod")
        .filter_map(|method| method.attribute("Algorithm"))
        .find(|algorithm| !FONT_ALGORITHMS.iter().copied().any(|font| algorithm.eq_ignore_ascii_case(font)))?;
    Some(drm_reason(algorithm))
}

/// A short English reason for [`Book::drm`]: what the algorithm is.
fn drm_reason(algorithm: &str) -> String {
    if algorithm.to_ascii_lowercase().contains("aes") {
        "content is encrypted (ADEPT)".to_string()
    } else {
        format!("content is encrypted ({algorithm})")
    }
}
