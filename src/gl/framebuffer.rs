//! Implementation blocks for the software pipeline's supporting types.

use super::*;

impl Framebuffer {
    pub(super) fn empty() -> Self {
        Framebuffer {
            texture_objects: std::array::from_fn(|_| None),
            renderbuffer_objects: std::array::from_fn(|_| None),
            color: 0,
            color_level: 0,
            color_target: GL_TEXTURE_2D,
            surface: Surface::new(1, 1, SurfaceKind::Pbuffer),
            depth: None,
            stencil: None,
            depth_texture: None,
            stencil_texture: None,
            depth_target: GL_TEXTURE_2D,
            stencil_target: GL_TEXTURE_2D,
        }
    }
}

impl DrawTarget {
    pub(super) fn depth_tested(&self, depth_test: bool) -> bool {
        depth_test
            && (self.framebuffer == 0 || self.depth.is_some() || self.depth_texture.is_some())
    }

    /// Whether the stencil test runs for this target.
    ///
    /// A framebuffer tests the stencil only when it has a plane attached. The default surface
    /// depends on the profile instead: a handset that reports no stencil bits has nothing to test
    /// against, even though this host keeps a plane for it.
    pub(super) fn stencil_tested(&self, stencil_test: bool, screen_has_stencil: bool) -> bool {
        if !stencil_test {
            return false;
        }
        if self.framebuffer == 0 {
            screen_has_stencil
        } else {
            self.stencil.is_some() || self.stencil_texture.is_some()
        }
    }
}

impl Gles {
    pub(super) fn framebuffer_status(&self, id: u32) -> u32 {
        if id == 0 {
            return GL_FRAMEBUFFER_COMPLETE_OES;
        }
        let Some(fb) = self.framebuffers.get(&id) else {
            return GL_FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT_OES;
        };
        let mut sizes = Vec::new();
        for slot in 0..3 {
            let entry = match slot {
                0 => (fb.color != 0).then_some((fb.color_level, fb.color_target)),
                1 => fb.depth_texture.map(|(_, l)| (l, fb.depth_target)),
                _ => fb.stencil_texture.map(|(_, l)| (l, fb.stencil_target)),
            };
            if let Some((level, target)) = entry {
                let Some(object) = self.attached_texture(id, slot) else {
                    return GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT_OES;
                };
                let t = object.lock();
                let Some(size) = t.face_size(target, level) else {
                    return GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT_OES;
                };
                let valid = match slot {
                    0 => {
                        t.uploaded
                            && t.face_rgba(target, level).is_some()
                            && !matches!(
                                t.internal,
                                GL_DEPTH_COMPONENT
                                    | GL_DEPTH_COMPONENT16_OES
                                    | GL_DEPTH_STENCIL_OES
                            )
                    }
                    1 => t.face_depth(target, level).is_some_and(|p| !p.is_empty()),
                    _ => t.face_stencil(target, level).is_some_and(|p| !p.is_empty()),
                };
                if !valid || size.0 == 0 || size.1 == 0 {
                    return GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT_OES;
                }
                sizes.push(size);
            }
        }
        for slot in 0..2 {
            if (if slot == 0 { fb.depth } else { fb.stencil }).is_some() {
                let Some(object) = self.attached_renderbuffer(id, slot) else {
                    return GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT_OES;
                };
                let rb = object.lock();
                if rb.width == 0
                    || rb.height == 0
                    || (if slot == 0 {
                        rb.depth.is_empty()
                    } else {
                        rb.stencil.is_empty()
                    })
                {
                    return GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT_OES;
                }
                sizes.push((rb.width, rb.height));
            }
        }
        if sizes.is_empty() {
            GL_FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT_OES
        } else if sizes.windows(2).any(|s| s[0] != s[1]) {
            GL_FRAMEBUFFER_INCOMPLETE_DIMENSIONS_OES
        } else {
            GL_FRAMEBUFFER_COMPLETE_OES
        }
    }
    pub(super) fn sync_framebuffer_color(&mut self) {
        let id = self.bound_framebuffer;
        let Some(object) = self.attached_texture(id, 0) else {
            let Some(fb) = self.framebuffers.get(&id) else {
                return;
            };
            let mut size = None;
            for slot in 0..2 {
                if let Some(object) = self.attached_renderbuffer(id, slot) {
                    let rb = object.lock();
                    size = Some((rb.width, rb.height));
                    break;
                }
                if let Some(object) = self.attached_texture(id, slot + 1) {
                    let (level, target) = if slot == 0 {
                        (fb.depth_texture.map_or(0, |(_, l)| l), fb.depth_target)
                    } else {
                        (fb.stencil_texture.map_or(0, |(_, l)| l), fb.stencil_target)
                    };
                    size = object.lock().face_size(target, level);
                    break;
                }
            }
            if let Some((w, h)) = size {
                let fb = self.framebuffers.get_mut(&id).unwrap();
                if (fb.surface.width, fb.surface.height) != (w, h) {
                    fb.surface = Surface::new(w, h, SurfaceKind::Pbuffer);
                }
            }
            return;
        };
        let fb = &self.framebuffers[&id];
        let (target, level) = (fb.color_target, fb.color_level);
        let t = object.lock();
        if let (Some((w, h)), Some(rgba)) = (t.face_size(target, level), t.face_rgba(target, level))
        {
            let fb = self.framebuffers.get_mut(&id).unwrap();
            if (fb.surface.width, fb.surface.height) != (w, h) {
                fb.surface = Surface::new(w, h, SurfaceKind::Pbuffer);
            }
            fb.surface.rgba = rgba;
        }
    }
}
