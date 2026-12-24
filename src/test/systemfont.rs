//! Tests for the face built from the machine's own font. The rasterizer needs a real font, so
//! what is pinned here without one is the face's metrics over a synthetic BBF: one file answers
//! Latin and ideographs, and the two widths come from the format's half-width rule.

use super::*;
use crate::encoding::TextEncoding;
use crate::font::Face;
use crate::makebbf::Cell;

#[test]
fn generic_handset_draws_escape_style_utf16_chinese_without_reinterpreting_it() {
    let mut rt = Runtime::new();
    assert_eq!(rt.device.encoding, g::AEE_ENC_UNICODE as u16);
    install(&mut rt, &[]);
    let text = "山区中的偏僻小镇-寒风镇。";
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let pointer = rt.cpu.mem.alloc(units.len() as u32 * 2, 2).unwrap();
    for (i, unit) in units.iter().enumerate() {
        rt.cpu.mem.write_u16(pointer + i as u32 * 2, u32::from(*unit)).unwrap();
    }
    let display = rt.display.create_display(&mut rt.cpu.mem, &mut rt.hle).unwrap();
    rt.display.draw_text(&mut rt.cpu.mem, display, g::AEE_FONT_NORMAL, pointer, -1, 0, 0, 0, g::IDF_TEXT_TRANSPARENT).unwrap();
    let run = rt.display.runs.last().unwrap();
    assert_eq!(run.text, text);
    assert_eq!(run.width, 12 * 16 + 8);
    assert!(rt.display.screenshot(&rt.cpu.mem).unwrap().chunks_exact(3).any(|pixel| pixel != [255, 255, 255]));
    let face = rt.display.face(g::AEE_FONT_NORMAL).unwrap();
    for ch in text.chars().filter(|ch| !ch.is_ascii()) {
        let Face::Bbf(font) = &face else { panic!("missing built-in font") };
        let key = face.glyph_key(ch, TextEncoding::Unicode).unwrap();
        assert_eq!(key, ch as u16);
        assert!(font.glyph_index(key).is_some(), "missing {ch}");
    }
}

#[test]
fn embedded_fonts_supply_twenty_pixel_handset_without_host_fonts() {
    let face = bundled_face(20, TextEncoding::Sjis, None).unwrap();
    assert_eq!(face.height(), 20);
    assert_eq!(face.advance('A' as u16), 10);
    assert_eq!(face.advance('日' as u16), 20);
    for ch in "日本語あア".chars() {
        let glyph = face.glyph(ch as u16);
        assert_ne!(glyph.index, face.header().undef_glyph);
        assert!((0..20).any(|y| (0..20).any(|x| face.bit(glyph.x + x, glyph.y + y))));
    }
    let mut rt = Runtime::new();
    rt.device.font_normal = 20;
    rt.device.font_large = 24;
    rt.font_class_px.insert(g::AEECLSID_BREWFONTS, 18);
    assert!(install_bundled(&mut rt, &[g::AEE_FONT_NORMAL, g::AEE_FONT_LARGE]));
    assert_eq!(rt.display.face(g::AEE_FONT_NORMAL).unwrap().height(), 20);
    assert_eq!(rt.font_class_faces.get(&g::AEECLSID_BREWFONTS).unwrap().height(), 18);
}

#[test]
fn bundled_fonts_have_real_multilingual_ink_and_exact_metrics() {
    for (encoding, sample, glyph_count) in [
        (TextEncoding::Latin1, "EnglishÀéñ", 352),
        (TextEncoding::Gbk, "中文简体", 27942),
        (TextEncoding::Sjis, "日本語あア", 28131),
        (TextEncoding::EucKr, "한글한국어", 39541),
    ] {
        for size in [12, 16, 24, 32] {
            let face = bundled_face(size, encoding, None).expect("bundled size");
            assert_eq!(face.header().version, 2);
            assert_eq!(face.header().glyph_count, glyph_count);
            assert_eq!(face.height(), size);
            assert_eq!(face.advance(0x41), size / 2);
            for ch in sample.chars() {
                let glyph = face.glyph(ch as u16);
                assert_ne!(glyph.index, face.header().undef_glyph, "{ch} at {size}");
                assert!(
                    (0..glyph.height)
                        .any(|y| (0..glyph.width).any(|x| face.bit(glyph.x + x, glyph.y + y))),
                    "empty {ch} at {size}"
                );
            }
            assert!(Arc::ptr_eq(
                &face,
                &bundled_face(size, encoding, None).unwrap()
            ));
        }
    }
}

#[test]
fn forced_region_overrides_device_encoding_for_the_embedded_face() {
    let face = bundled_face(
        16,
        TextEncoding::Gbk,
        Some(Region::Japanese),
    )
    .expect("forced Japanese face");
    assert_eq!(face.header().glyph_count, 28131);
    let glyph = face.glyph('あ' as u16);
    assert_ne!(glyph.index, face.header().undef_glyph);
}

#[test]
fn bundled_install_preserves_custom_normal_and_supplies_other_slots() {
    let mut rt = Runtime::new();
    let custom = cjk_face(16);
    rt.display
        .install_face(g::AEE_FONT_NORMAL, Face::Bbf(Arc::clone(&custom)));
    assert!(install_bundled(
        &mut rt,
        &[g::AEE_FONT_BOLD, g::AEE_FONT_LARGE, g::AEE_FONT_ITALIC]
    ));
    let Some(Face::Bbf(normal)) = rt.display.face(g::AEE_FONT_NORMAL) else {
        panic!("custom face lost")
    };
    assert!(Arc::ptr_eq(&normal, &custom));
    assert_eq!(rt.display.face(g::AEE_FONT_LARGE).unwrap().height(), 32);
    assert_eq!(
        rt.font_class_faces
            .get(&g::KDDI_FONT_FIXED12X12)
            .unwrap()
            .height(),
        12
    );
}

/// A face with one ideograph whose ink sits in the middle of its cell, so a test can tell where
/// the cell landed without knowing which way the bitmap rows run.
fn cjk_face(size: u16) -> Arc<bbf::Bbf> {
    let ink_at = usize::from(size / 2) * usize::from(size) + usize::from(size / 2);
    let mut ink = vec![false; usize::from(size) * usize::from(size)];
    ink[ink_at] = true;
    let blank = vec![false; usize::from(size) * usize::from(size)];
    let cells = vec![
        Cell {
            ch: 0x20,
            width: size,
            ink: blank.clone(),
        },
        Cell {
            ch: 0x41,
            width: size,
            ink: blank,
        },
        Cell {
            ch: 0x4E2D,
            width: size,
            ink,
        },
    ];
    let bytes = makebbf::encode(&cells, size, size / 4, 0x80);
    Arc::new(bbf::Bbf::parse(&bytes).expect("the encoder's own output"))
}

#[test]
fn one_rasterized_face_answers_latin_and_ideographs_at_their_own_widths() {
    let face = Face::Bbf(cjk_face(SIZE));
    assert_eq!(
        face.advance_of_char('\u{4e2d}', TextEncoding::Unicode),
        16,
        "an ideograph is a full cell"
    );
    assert_eq!(
        face.advance_of_char('A', TextEncoding::Unicode),
        8,
        "Latin is half of one, by code point"
    );
    assert_eq!(face.height(), 16, "the cell a pack lays lines out by");
    assert_eq!(
        face.scale(),
        1,
        "a cell is already the size it was drawn at"
    );
    assert_eq!(
        face.measure_text("A\u{4e2d}", TextEncoding::Unicode),
        8 + 16,
        "a BBF face measures a run as the sum of its own advances; its cell already carries the gap"
    );
}

/// `AEE_FONT_LARGE` has no magnification available: the designator's face is rasterized at its own
/// size, so its metrics come from that file and not from the normal one.
#[test]
fn the_large_designator_comes_from_its_own_rasterization() {
    let face = Face::Bbf(cjk_face(LARGE_SIZE));
    assert_eq!(face.height(), 32);
    assert_eq!(face.advance_of_char('\u{4e2d}', TextEncoding::Unicode), 32);
    assert_eq!(face.advance_of_char('A', TextEncoding::Unicode), 16);
}

/// The cell the synthetic face carries is where the face says it is: the advance and the bitmap
/// are the same object, so a caller that steps by `advance_of` cannot drift.
#[test]
fn the_cell_is_what_the_face_parsed() {
    let cjk = cjk_face(SIZE);
    let glyph = cjk.glyph(0x4E2D);
    assert_eq!(cjk.advance(0x4E2D), 16);
    assert!(
        cjk.bit(glyph.x + 8, glyph.y + 8),
        "the cell's own ink, halfway across"
    );
    assert!(
        !cjk.bit(glyph.x, glyph.y),
        "and nothing where the cell is blank"
    );
    assert_eq!(cjk.advance(0x41), 8, "ASCII is half-width on this face");
}

/// The whole path a run takes: a real font file on this machine → a BBF face with ideographs in
/// it. Named through the environment like the sample set audio samples, because a machine without the
/// font is not a failure of this host.
#[test]
fn a_named_system_font_rasterizes_into_a_face() {
    let Ok(path) = std::env::var("QUOIN_FONT") else {
        eprintln!("skipped: QUOIN_FONT is not set");
        return;
    };
    let face = Face::Bbf(wide_face(&path, SIZE).expect("the font named by QUOIN_FONT rasterizes"));
    assert!(
        source_has_wide_scripts(&std::fs::read(&path).expect("read QUOIN_FONT")),
        "a face selected for the guest must name a CJK code point"
    );
    assert_eq!(face.height(), u32::from(SIZE));
    assert_eq!(
        face.advance_of_char('\u{4e2d}', TextEncoding::Unicode),
        u32::from(SIZE),
        "the face has a full-width cell for a CJK character"
    );
    assert_eq!(
        face.advance_of_char('A', TextEncoding::Unicode),
        u32::from(SIZE) / 2,
        "and a half-width one for A"
    );

    let large = Face::Bbf(wide_face(&path, LARGE_SIZE).expect("the large face rasterizes"));
    assert_eq!(large.height(), u32::from(LARGE_SIZE));
    assert_eq!(
        large.advance_of_char('A', TextEncoding::Unicode),
        u32::from(LARGE_SIZE) / 2,
        "the large designator is its own file, not a magnified one"
    );
}

/// A Latin face rasterizes into a readable face and then answers every ideograph with the
/// undefined glyph. The install loop must be able to tell the two apart *before* it pays for a
/// rasterization, which is what the synthetic faces here pin.
#[test]
fn a_face_with_only_latin_is_not_a_wide_face() {
    let blank = vec![false; usize::from(SIZE) * usize::from(SIZE)];
    let bytes = makebbf::encode(
        &[Cell {
            ch: 0x41,
            width: SIZE,
            ink: blank,
        }],
        SIZE,
        SIZE / 4,
        0x80,
    );
    let latin = bbf::Bbf::parse(&bytes).expect("the encoder's own output");
    assert!(!face_has_wide_scripts(&latin), "A alone is not a CJK face");
    assert!(
        face_has_wide_scripts(&cjk_face(SIZE)),
        "the face with a CJK character is"
    );
}
