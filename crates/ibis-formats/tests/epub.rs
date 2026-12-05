// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! The EPUB reader: the container (`mimetype`, `META-INF/container.xml`), the
//! package (metadata, manifest, spine), the table of contents (EPUB 3's nav
//! document, EPUB 2's NCX), fixed layout and DRM.
//!
//! Every book here is written by the test itself, so the parts stay readable
//! side by side with what the reader makes of them.
use ibis_formats::epub::{is_epub, parse, read_resource};

/// The `mimetype` an EPUB holds.
const MIMETYPE: &str = "application/epub+zip";

/// An EPUB of `parts`, each entry named and written in order.
fn epub(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ibis_formats::ibis_ooxml::zip::Writer::new();
    for &(name, data) in parts {
        writer.add(name, Default::default(), data).unwrap();
    }
    writer.finish().unwrap()
}

/// `META-INF/container.xml` naming `opf` (the path of the package document).
fn container(opf: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="{opf}" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#
    )
}

/// A content document holding `text`.
fn chapter(text: &str) -> String {
    format!(r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p>{text}</p></body></html>"#)
}

#[test]
fn an_epub3_book_reads_its_title_spine_and_two_level_nav() {
    let ch1 = chapter("one");
    let ch2 = chapter("two");
    // The manifest lists the second chapter first: the spine, not the manifest, gives the order.
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="bookid">urn:uuid:6a1f</dc:identifier>
    <dc:title>テストの本</dc:title>
    <dc:language>ja</dc:language>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch2" href="ch2.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
  </spine>
</package>"#;
    let nav = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
  <body><nav epub:type="toc" id="toc"><h1>目次</h1>
    <ol>
      <li><a href="ch1.xhtml">第一章</a>
        <ol><li><a href="ch1.xhtml#s1">第一節</a></li></ol>
      </li>
      <li><a href="ch2.xhtml">第二章</a></li>
    </ol>
  </nav></body>
</html>"#;
    let data = epub(&[
        ("mimetype", MIMETYPE.as_bytes()),
        ("META-INF/container.xml", container("EPUB/content.opf").as_bytes()),
        ("EPUB/content.opf", opf.as_bytes()),
        ("EPUB/ch1.xhtml", ch1.as_bytes()),
        ("EPUB/ch2.xhtml", ch2.as_bytes()),
        ("EPUB/nav.xhtml", nav.as_bytes()),
    ]);

    assert!(is_epub(&data));
    let book = parse(&data).unwrap();
    assert_eq!(book.version, "3.0");
    assert_eq!(book.opf_dir, "EPUB");
    assert_eq!(book.metadata.title.as_deref(), Some("テストの本"));
    // The reading order is the spine's: ch1 before ch2, though the manifest names ch2 first.
    assert_eq!(book.spine.iter().map(|item| item.href.as_str()).collect::<Vec<_>>(), ["ch1.xhtml", "ch2.xhtml"]);
    // The nav document's list, two levels deep: the hrefs are relative to the package document.
    assert_eq!(book.nav.len(), 2);
    assert_eq!(book.nav[0].title, "第一章");
    assert_eq!(book.nav[0].href, "ch1.xhtml");
    assert_eq!(book.nav[0].children.len(), 1);
    assert_eq!(book.nav[0].children[0].title, "第一節");
    assert_eq!(book.nav[0].children[0].href, "ch1.xhtml#s1");
    assert_eq!(book.nav[1].title, "第二章");
    assert!(book.nav[1].children.is_empty());
    // A book without fixed layout and without encryption.
    assert!(!book.fixed_layout);
    assert_eq!(book.drm, None);
    // The bytes of the first chapter, by the href the spine gives.
    let bytes = read_resource(&data, &book.opf_dir, &book.spine[0].href).unwrap();
    assert_eq!(bytes, ch1.as_bytes());
}

#[test]
fn a_fixed_layout_book_with_adept_encryption_says_so() {
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>雑誌</dc:title>
    <meta property="rendition:layout">pre-paginated</meta>
  </metadata>
  <manifest>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="font" href="font.otf" media-type="application/vnd.ms-opentype"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"#;
    // ADEPT (the encryption Adobe's reading systems use) over one content document.
    let encrypted = r#"<?xml version="1.0" encoding="UTF-8"?>
<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#">
  <enc:EncryptedData>
    <enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes128-cbc"/>
    <enc:CipherData><enc:CipherReference URI="EPUB/ch1.xhtml"/></enc:CipherData>
  </enc:EncryptedData>
</encryption>"#;
    let data = epub(&[
        ("mimetype", MIMETYPE.as_bytes()),
        ("META-INF/container.xml", container("EPUB/content.opf").as_bytes()),
        ("META-INF/encryption.xml", encrypted.as_bytes()),
        ("EPUB/content.opf", opf.as_bytes()),
        ("EPUB/ch1.xhtml", chapter("one").as_bytes()),
    ]);
    let book = parse(&data).unwrap();
    assert!(book.fixed_layout, "the metadata says pre-paginated");
    let drm = book.drm.as_deref().expect("the content is encrypted");
    assert!(drm.contains("ADEPT"), "{drm}");

    // The same book whose encryption.xml only obfuscates a font is not encrypted: a reader undoes it without a key.
    let fonts_only = r#"<?xml version="1.0" encoding="UTF-8"?>
<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container" xmlns:enc="http://www.w3.org/2001/04/xmlenc#">
  <enc:EncryptedData>
    <enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/>
    <enc:CipherData><enc:CipherReference URI="EPUB/font.otf"/></enc:CipherData>
  </enc:EncryptedData>
  <enc:EncryptedData>
    <enc:EncryptionMethod Algorithm="http://ns.adobe.com/pdf/enc#RC"/>
    <enc:CipherData><enc:CipherReference URI="EPUB/font2.otf"/></enc:CipherData>
  </enc:EncryptedData>
</encryption>"#;
    let data = epub(&[
        ("mimetype", MIMETYPE.as_bytes()),
        ("META-INF/container.xml", container("EPUB/content.opf").as_bytes()),
        ("META-INF/encryption.xml", fonts_only.as_bytes()),
        ("EPUB/content.opf", opf.as_bytes()),
        ("EPUB/ch1.xhtml", chapter("one").as_bytes()),
    ]);
    assert_eq!(parse(&data).unwrap().drm, None);
}

#[test]
fn an_epub_without_a_mimetype_entry_is_still_a_book() {
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>なし</dc:title></metadata>
  <manifest><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"#;
    // No `mimetype` entry: the container alone says what this zip is.
    let data = epub(&[
        ("META-INF/container.xml", container("EPUB/content.opf").as_bytes()),
        ("EPUB/content.opf", opf.as_bytes()),
        ("EPUB/ch1.xhtml", chapter("one").as_bytes()),
    ]);
    assert!(is_epub(&data));
    let book = parse(&data).unwrap();
    assert_eq!(book.metadata.title.as_deref(), Some("なし"));
    assert_eq!(book.spine.len(), 1);
    assert!(book.nav.is_empty(), "a book with neither a nav document nor an NCX has no contents");
}

#[test]
fn an_epub2_book_reads_its_ncx() {
    let opf = r#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="bookid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="bookid">urn:uuid:0b2c</dc:identifier>
    <dc:title>古い本</dc:title>
  </metadata>
  <manifest>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="ch2.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
  </spine>
</package>"#;
    let ncx = r#"<?xml version="1.0" encoding="UTF-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <head><meta name="dtb:uid" content="urn:uuid:0b2c"/></head>
  <docTitle><text>古い本</text></docTitle>
  <navMap>
    <navPoint id="n1" playOrder="1">
      <navLabel><text>第一章</text></navLabel>
      <content src="ch1.xhtml"/>
      <navPoint id="n1-1" playOrder="2">
        <navLabel><text>第一節</text></navLabel>
        <content src="ch1.xhtml#s1"/>
      </navPoint>
    </navPoint>
    <navPoint id="n2" playOrder="3">
      <navLabel><text>第二章</text></navLabel>
      <content src="ch2.xhtml"/>
    </navPoint>
  </navMap>
</ncx>"#;
    let data = epub(&[
        ("mimetype", MIMETYPE.as_bytes()),
        ("META-INF/container.xml", container("OEBPS/content.opf").as_bytes()),
        ("OEBPS/content.opf", opf.as_bytes()),
        ("OEBPS/ch1.xhtml", chapter("one").as_bytes()),
        ("OEBPS/ch2.xhtml", chapter("two").as_bytes()),
        ("OEBPS/toc.ncx", ncx.as_bytes()),
    ]);
    let book = parse(&data).unwrap();
    assert_eq!(book.version, "2.0");
    assert_eq!(book.opf_dir, "OEBPS");
    assert_eq!(book.nav.len(), 2);
    assert_eq!(book.nav[0].title, "第一章");
    assert_eq!(book.nav[0].href, "ch1.xhtml");
    assert_eq!(book.nav[0].children.len(), 1);
    assert_eq!(book.nav[0].children[0].title, "第一節");
    assert_eq!(book.nav[0].children[0].href, "ch1.xhtml#s1");
    assert_eq!(book.nav[1].title, "第二章");
    assert_eq!(read_resource(&data, &book.opf_dir, &book.nav[1].href).unwrap(), chapter("two").as_bytes());
}
