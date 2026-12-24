//! Resource-free system font installation. Frontends supply parsed BBF faces by cell size.
//! Parsing, resizing, glyph mapping and rendering live in the core; resource ownership does not.
use crate::{abi::generated as g, bbf, font::Face, runtime::Runtime};
use std::sync::Arc;
pub const SIZE: u16 = 16;
pub const LARGE_SIZE: u16 = 32;

/// Attach caller-supplied faces to the requested missing designators and device font classes.
/// A provider can serve its own files, embedded resources or generated faces; the core does no I/O.
pub fn install_from_provider(
    rt: &mut Runtime,
    missing: &[u32],
    mut provider: impl FnMut(u16) -> Option<Arc<bbf::Bbf>>,
) -> bool {
    if rt
        .font_class_px
        .values()
        .any(|size| *size != 0 && !(4..=128).contains(size))
    {
        return false;
    }
    let Some(normal) = provider(rt.device.font_normal) else { return false; };
    let Some(large) = provider(rt.device.font_large) else { return false; };
    let condense = |face: Arc<bbf::Bbf>| match rt.font_advance_px {
        Some(px) => face.condensed(px).map(Arc::new).unwrap_or(face),
        None => face,
    };
    let normal = condense(normal);
    let large = condense(large);
    if missing.contains(&g::AEE_FONT_NORMAL) {
        rt.display
            .install_face(g::AEE_FONT_NORMAL, Face::Bbf(Arc::clone(&normal)));
    }
    if missing.contains(&g::AEE_FONT_LARGE) {
        rt.display.install_face(g::AEE_FONT_LARGE, Face::Bbf(large));
    }
    if missing.contains(&g::AEE_FONT_BOLD) {
        let base = rt
            .display
            .face(g::AEE_FONT_NORMAL)
            .unwrap_or(Face::Bbf(normal));
        rt.display.install_face(g::AEE_FONT_BOLD, base.emboldened());
    }
    install_derived(rt, missing);
    let advance = rt.font_advance_px;
    let mut face_at = |size| {
        provider(size).map(|face| match advance {
            Some(px) => face.condensed(px).map(Arc::new).unwrap_or(face),
            None => face,
        })
    };
    for (&cls, &size) in &rt.font_class_px {
        if let Some(face) = face_at(size) {
            rt.font_class_faces.insert(cls, Face::Bbf(face));
        }
    }
    for (cls, size, bold) in [
        (g::KDDI_FONT_FIXED12X12, 12, false),
        (g::KDDI_FONT_FIXED12X12B, 12, true),
        (g::KDDI_FONT_FIXED16X16, 16, false),
        (g::KDDI_FONT_FIXED16X16B, 16, true),
        (g::KDDI_FONT_FIXED24X24B, 24, true),
        (g::KDDI_FONT_FIXED32X32, 32, false),
        (g::KDDI_FONT_FIXED32X32B, 32, true),
    ] {
        if let Some(face) = face_at(size) {
            rt.font_class_faces.insert(
                cls,
                if bold {
                    Face::Bbf(Arc::new(face.emboldened()))
                } else {
                    Face::Bbf(face)
                },
            );
        }
    }
    true
}


pub fn install_derived(rt: &mut Runtime, missing: &[u32]) {
    let copy = |rt: &mut Runtime, from: u32, to: u32| {
        if missing.contains(&to) {
            if let Some(face) = rt.display.face(from) {
                rt.display.install_face(to, face);
            }
        }
    };
    copy(rt, g::AEE_FONT_NORMAL, g::AEE_FONT_ITALIC);
    copy(rt, g::AEE_FONT_LARGE, g::AEE_FONT_LARGE_ITALIC);
    copy(rt, g::AEE_FONT_BOLD, g::AEE_FONT_BOLD_ITALIC);
}


#[cfg(test)]
#[path = "test/systemfont.rs"]
mod tests;
