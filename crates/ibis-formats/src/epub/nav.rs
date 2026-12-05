// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The table of contents of an EPUB: EPUB 3's nav document (the XHTML the
//! manifest marks with the `nav` property, whose `<nav epub:type="toc">` holds
//! a nested `<ol>`) or, when the book has no such document, EPUB 2's NCX (the
//! `application/x-dtbncx+xml` part the spine's `toc` attribute names, whose
//! `<navMap>` holds nested `<navPoint>`s).
//!
//! A contents part that cannot be read, or that has no contents list, leaves
//! the list empty: a broken table of contents does not stop a book from
//! opening.

use roxmltree::Node;

use super::container::{ManifestItem, child, resolve, xml_of};
use crate::zip::Archive;

/// The media type of an EPUB 2 NCX part.
const NCX_MEDIA_TYPE: &str = "application/x-dtbncx+xml";

/// One entry of the table of contents: a `<li>` of the nav document, a
/// `<navPoint>` of the NCX.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavEntry {
    /// The title as the contents part writes it (the text of the `<a>`, the
    /// `<navLabel>`'s `<text>`), trimmed.
    pub title: String,
    /// Where the entry points, relative to the package document (as
    /// [`ManifestItem::href`] is, so that it goes with the book's
    /// [`super::Book::opf_dir`] to [`super::read_resource`]). Empty when the
    /// entry points nowhere (a `<span>`, a `<navPoint>` without a `<content>`).
    pub href: String,
    /// The entries nested under this one, in the order the part lists them.
    pub children: Vec<NavEntry>,
}

/// The table of contents of the book: the nav document's list when the
/// manifest has one, the NCX's otherwise, empty when it has neither.
pub(crate) fn read_toc(archive: &Archive<'_>, package: Node<'_, '_>, manifest: &[ManifestItem], opf_dir: &str) -> Vec<NavEntry> {
    let nav = manifest.iter().find(|item| item.properties.iter().any(|property| property.as_str() == "nav"));
    if let Some(entries) = nav.and_then(|item| read_nav_document(archive, item, opf_dir)) {
        return entries;
    }
    ncx_part(package, manifest).and_then(|item| read_ncx(archive, item, opf_dir)).unwrap_or_default()
}

/// The entries of the nav document `item` names: `None` when it cannot be read
/// or holds no `toc` list.
fn read_nav_document(archive: &Archive<'_>, item: &ManifestItem, opf_dir: &str) -> Option<Vec<NavEntry>> {
    let name = resolve(opf_dir, &item.href);
    let bytes = archive.read(&name).ok().flatten()?;
    let doc = xml_of(&item.href, &bytes).ok()?;
    let nav = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "nav" && is_toc(*n))?;
    let list = child(nav, "ol")?;
    Some(read_list(list, &relative_dir(opf_dir, &name)))
}

/// Whether `nav` is the table of contents: `epub:type="toc"` (the prefix is
/// dropped by the parser, the namespace is not checked) or a plain `type`.
fn is_toc(nav: Node<'_, '_>) -> bool {
    nav.attributes().any(|attribute| attribute.name() == "type" && attribute.value().split_ascii_whitespace().any(|token| token == "toc"))
}

/// The entries of an `<ol>`: one per `<li>`, each with the `<ol>` it nests.
fn read_list(list: Node<'_, '_>, dir: &str) -> Vec<NavEntry> {
    list.children()
        .filter(|n| n.is_element() && n.tag_name().name() == "li")
        .map(|item| {
            // The title and the target are the first `<a>` (or `<span>`, which points nowhere).
            let link = item.children().find(|n| n.is_element() && matches!(n.tag_name().name(), "a" | "span"));
            let title = link.map(text_of).unwrap_or_default();
            let href = link.and_then(|n| n.attribute("href")).map(|href| in_dir(dir, href)).unwrap_or_default();
            let children = child(item, "ol").map(|nested| read_list(nested, dir)).unwrap_or_default();
            NavEntry { title, href, children }
        })
        .collect()
}

/// The NCX part of the book: the one the spine's `toc` attribute names, else
/// the first `application/x-dtbncx+xml` item of the manifest.
fn ncx_part<'a>(package: Node<'_, '_>, manifest: &'a [ManifestItem]) -> Option<&'a ManifestItem> {
    let named = child(package, "spine").and_then(|spine| spine.attribute("toc")).and_then(|id| manifest.iter().find(|item| item.id == id));
    named.or_else(|| manifest.iter().find(|item| item.media_type == NCX_MEDIA_TYPE))
}

/// The entries of the NCX `item` names: `None` when it cannot be read or holds
/// no `navMap`.
fn read_ncx(archive: &Archive<'_>, item: &ManifestItem, opf_dir: &str) -> Option<Vec<NavEntry>> {
    let name = resolve(opf_dir, &item.href);
    let bytes = archive.read(&name).ok().flatten()?;
    let doc = xml_of(&item.href, &bytes).ok()?;
    let map = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "navMap")?;
    let dir = relative_dir(opf_dir, &name);
    Some(map.children().filter(|n| n.is_element() && n.tag_name().name() == "navPoint").map(|point| read_nav_point(point, &dir)).collect())
}

/// One `<navPoint>`: its `<navLabel>`'s text, its `<content>`'s `src` and the
/// points nested under it.
fn read_nav_point(point: Node<'_, '_>, dir: &str) -> NavEntry {
    let title = child(point, "navLabel").and_then(|label| child(label, "text")).map(text_of).unwrap_or_default();
    let href = child(point, "content").and_then(|content| content.attribute("src")).map(|src| in_dir(dir, src)).unwrap_or_default();
    let children = point.children().filter(|n| n.is_element() && n.tag_name().name() == "navPoint").map(|nested| read_nav_point(nested, dir)).collect();
    NavEntry { title, href, children }
}

/// The text `node` holds, its whitespace trimmed.
///
/// Only the text nodes under `node` are taken: an element's own `text()` is its
/// first text child's, which `descendants()` yields again (the node itself is
/// the first of them), so taking both doubles the first run of text.
fn text_of(node: Node<'_, '_>) -> String {
    node.descendants().filter(Node::is_text).filter_map(|n| n.text()).collect::<String>().trim().to_string()
}

/// The directory `name` (an entry of the archive) is in, relative to the
/// package document in `opf_dir`: `""` when both are in the same directory,
/// `".."` for one level up (a contents part beside the package's parent), the
/// directory itself for a subdirectory.
fn relative_dir(opf_dir: &str, name: &str) -> String {
    let base: Vec<&str> = opf_dir.split('/').filter(|s| !s.is_empty()).collect();
    let mut parts: Vec<&str> = name.split('/').filter(|s| !s.is_empty()).collect();
    parts.pop(); // the file itself
    let common = base.iter().zip(&parts).take_while(|(a, b)| a == b).count();
    let mut dir: Vec<&str> = vec![".."; base.len() - common];
    dir.extend(&parts[common..]);
    dir.join("/")
}

/// `href`, which is relative to the directory `dir`, as a path relative to the
/// package document.
fn in_dir(dir: &str, href: &str) -> String {
    if dir.is_empty() || href.is_empty() {
        href.to_string()
    } else {
        format!("{dir}/{href}")
    }
}
