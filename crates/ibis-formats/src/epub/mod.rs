// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! EPUB books (`.epub`): what the container says a book is.
//!
//! [`is_epub`] tells an EPUB from other zips, [`parse`] reads what the
//! container names (the package document: the metadata, the manifest and the
//! spine), and [`read_resource`] hands out the bytes of a manifest item.
//!
//! [`parse`] also reads the table of contents (the NCX of EPUB 2, the nav
//! document of EPUB 3: [`NavEntry`]), whether the book is fixed layout
//! ([`Book::fixed_layout`]) and whether it is encrypted ([`Book::drm`]).

use ibis_doc_model::{EmuRect, ShapeKind};

mod container;
mod flow;
mod nav;

pub use container::*;
pub use flow::*;
pub use nav::*;

/// Open an EPUB book for reading and for saving as a `.docx`: its chapters,
/// in the spine's order, as one flowing document
/// ([`ibis_doc_model::Presentation::flow`]).
///
/// A book that is encrypted ([`Book::drm`]) cannot be read: it is an error.
/// The book itself is only read, never written: what a saving writes is the
/// Word document the flow is laid out into, so the `.epub` file stays as it
/// is.
pub fn open(data: Vec<u8>) -> Result<crate::Opened, crate::Error> {
    let book = container::parse(&data)?;
    if let Some(reason) = &book.drm {
        return Err(crate::Error::new(format!("this EPUB is encrypted ({reason})")));
    }
    let flow = flow::read_book(&book, &data)?;

    // The flow is the book; the presentation around it (and the source that a
    // saving needs) is the blank Word document the reading view lays it out
    // into.
    let mut opened = crate::open(crate::blank_file(crate::Kind::Document)?)?;
    let page_size = flow.page.size;
    let document = std::sync::Arc::new(flow);
    opened.presentation.slide_size = page_size;
    if let Some(slide) = opened.presentation.slides.first_mut() {
        if let Some(shape) = slide.shapes.first_mut() {
            shape.frame = EmuRect::new(0, 0, page_size.width, page_size.height);
            shape.kind = ShapeKind::Page {
                document: document.clone(),
                index: 0,
            };
        }
    }
    opened.presentation.flow = Some(document);
    Ok(opened)
}
