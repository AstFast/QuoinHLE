use super::*;
use crate::makebbf::{self, Cell};

fn generated_face(size: u16) -> Arc<bbf::Bbf> {
    let cells: Vec<_> = ['A', '中', '文'].into_iter().map(|ch| Cell {
        ch: ch as u16, width: size, ink: vec![true; size as usize * size as usize],
    }).collect();
    Arc::new(bbf::Bbf::parse(&makebbf::encode(&cells, size, size / 4, 0x80)).unwrap())
}

#[test]
fn supplied_faces_fill_designators_and_handset_classes_without_resource_lookup() {
    let mut rt = Runtime::new();
    rt.device.font_normal = 20;
    rt.device.font_large = 32;
    rt.font_class_px.insert(g::AEECLSID_BREWFONTS, 18);
    assert!(install_from_provider(&mut rt, &[g::AEE_FONT_NORMAL, g::AEE_FONT_LARGE, g::AEE_FONT_BOLD, g::AEE_FONT_ITALIC], |size| Some(generated_face(size))));
    assert_eq!(rt.display.face(g::AEE_FONT_NORMAL).unwrap().height(), 20);
    assert_eq!(rt.display.face(g::AEE_FONT_ITALIC).unwrap().height(), 20);
    assert_eq!(rt.font_class_faces.get(&g::AEECLSID_BREWFONTS).unwrap().height(), 18);
    assert_eq!(rt.font_class_faces.get(&g::KDDI_FONT_FIXED12X12).unwrap().height(), 12);
}

#[test]
fn supplied_fallback_preserves_an_explicit_designator() {
    let mut rt = Runtime::new();
    let custom = generated_face(16);
    rt.display.install_face(g::AEE_FONT_NORMAL, Face::Bbf(Arc::clone(&custom)));
    assert!(install_from_provider(&mut rt, &[g::AEE_FONT_BOLD, g::AEE_FONT_LARGE], |size| Some(generated_face(size))));
    let Face::Bbf(kept) = rt.display.face(g::AEE_FONT_NORMAL).unwrap() else { panic!("custom face lost") };
    assert!(Arc::ptr_eq(&kept, &custom));
}

#[test]
fn an_unavailable_provider_does_not_replace_existing_faces() {
    let mut rt = Runtime::new();
    let custom = generated_face(16);
    rt.display.install_face(g::AEE_FONT_NORMAL, Face::Bbf(Arc::clone(&custom)));
    assert!(!install_from_provider(&mut rt, &[g::AEE_FONT_NORMAL], |_| None));
    let Face::Bbf(kept) = rt.display.face(g::AEE_FONT_NORMAL).unwrap() else { panic!("custom face lost") };
    assert!(Arc::ptr_eq(&kept, &custom));
}
