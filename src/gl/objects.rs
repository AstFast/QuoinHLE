use super::*;
use parking_lot::{ArcMutexGuard, RawMutex};

pub(super) type ObjectGuard<T> = ArcMutexGuard<RawMutex, T>;

pub(super) struct ObjectRef<T>(Arc<parking_lot::Mutex<T>>);
impl<T> Clone for ObjectRef<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> ObjectRef<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(parking_lot::Mutex::new(value)))
    }
    pub fn lock(&self) -> ObjectGuard<T> {
        self.0.lock_arc()
    }
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    #[cfg(test)]
    pub fn weak(&self) -> std::sync::Weak<parking_lot::Mutex<T>> {
        Arc::downgrade(&self.0)
    }
}

// Namespace copies must share the namespace too. Otherwise an inactive context
// retains every deleted name until its next context switch, even with no binding.
pub(super) struct ObjectStore<T>(Arc<parking_lot::Mutex<HashMap<u32, ObjectRef<T>>>>);
impl<T> Clone for ObjectStore<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> ObjectStore<T> {
    pub fn new() -> Self {
        Self(Arc::new(parking_lot::Mutex::new(HashMap::new())))
    }
    pub fn len(&self) -> usize {
        self.0.lock().len()
    }
    pub fn contains_key(&self, name: &u32) -> bool {
        self.0.lock().contains_key(name)
    }
    pub fn object(&self, name: u32) -> Option<ObjectRef<T>> {
        self.0.lock().get(&name).cloned()
    }
    pub fn get(&self, name: &u32) -> Option<ObjectGuard<T>> {
        self.object(*name).map(|o| o.lock())
    }
    pub fn ensure(&self, name: u32, value: impl FnOnce() -> T) -> ObjectRef<T> {
        self.0
            .lock()
            .entry(name)
            .or_insert_with(|| ObjectRef::new(value()))
            .clone()
    }
    #[cfg(test)]
    pub fn insert(&self, name: u32, value: T) {
        let existing = self.object(name);
        if let Some(object) = existing {
            *object.lock() = value;
        } else {
            self.0.lock().insert(name, ObjectRef::new(value));
        }
    }
    pub fn remove(&self, name: &u32) -> Option<ObjectRef<T>> {
        self.0.lock().remove(name)
    }
    pub fn generate(&self, next: &mut u32, value: impl FnOnce() -> T) -> Option<u32> {
        let mut names = self.0.lock();
        let name = Gles::unused_name(next, &names)?;
        names.insert(name, ObjectRef::new(value()));
        Some(name)
    }
}

impl Gles {
    pub(super) fn texture_object(&self, unit: usize, target: u32) -> ObjectRef<Texture> {
        let cube = target == GL_TEXTURE_CUBE_MAP || cube_face(target).is_some();
        let (name, held) = if cube {
            (
                self.bound_cube_texture[unit],
                &self.bound_cube_objects[unit],
            )
        } else {
            (self.bound_texture[unit], &self.bound_texture_objects[unit])
        };
        held.clone()
            .or_else(|| {
                if name != 0 {
                    self.textures.object(name)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| self.default_textures[cube as usize].clone())
    }
    pub(super) fn api_texture(&self, unit: usize, target: u32) -> ObjectGuard<Texture> {
        self.texture_object(unit, target).lock()
    }
    pub(super) fn texture_name(&self, unit: usize, target: u32) -> u32 {
        if target == GL_TEXTURE_CUBE_MAP || cube_face(target).is_some() {
            self.bound_cube_texture[unit]
        } else {
            self.bound_texture[unit]
        }
    }
    pub(super) fn sampling_target(&self, unit: usize) -> Option<u32> {
        if self.texture_cube[unit] {
            Some(GL_TEXTURE_CUBE_MAP)
        } else if self.texture_2d[unit] {
            Some(GL_TEXTURE_2D)
        } else {
            None
        }
    }
    pub(super) fn unit_texture(&self, unit: usize) -> Option<ObjectGuard<Texture>> {
        self.sampling_target(unit)
            .map(|target| self.api_texture(unit, target))
    }
    pub(super) fn store_texture(&self, unit: usize, target: u32, value: Texture) {
        *self.api_texture(unit, target) = value;
    }
    pub(super) fn bind_texture(&mut self, target: u32, name: u32) -> bool {
        if !matches!(target, GL_TEXTURE_2D | GL_TEXTURE_CUBE_MAP) {
            self.set_error(GL_INVALID_ENUM);
            return false;
        }
        let object = if name == 0 {
            None
        } else {
            let object = self.textures.ensure(name, Texture::white);
            {
                let mut texture = object.lock();
                if texture.target != 0 && texture.target != target {
                    self.set_error(GL_INVALID_OPERATION);
                    return false;
                }
                texture.target = target;
            }
            Some(object)
        };
        let unit = self.active_texture;
        if target == GL_TEXTURE_CUBE_MAP {
            self.bound_cube_texture[unit] = name;
            self.bound_cube_objects[unit] = object;
        } else {
            self.bound_texture[unit] = name;
            self.bound_texture_objects[unit] = object;
        }
        true
    }
    pub(super) fn renderbuffer_object(&self) -> Option<ObjectRef<Renderbuffer>> {
        self.bound_renderbuffer_object
            .clone()
            .or_else(|| self.renderbuffers.object(self.bound_renderbuffer))
    }
    pub(super) fn attached_texture(&self, fb: u32, slot: usize) -> Option<ObjectRef<Texture>> {
        let fb = self.framebuffers.get(&fb)?;
        fb.texture_objects[slot].clone().or_else(|| {
            let name = match slot {
                0 => fb.color,
                1 => fb.depth_texture?.0,
                _ => fb.stencil_texture?.0,
            };
            (name != 0).then(|| self.textures.object(name)).flatten()
        })
    }
    pub(super) fn attached_renderbuffer(
        &self,
        fb: u32,
        slot: usize,
    ) -> Option<ObjectRef<Renderbuffer>> {
        let fb = self.framebuffers.get(&fb)?;
        fb.renderbuffer_objects[slot].clone().or_else(|| {
            self.renderbuffers
                .object(if slot == 0 { fb.depth? } else { fb.stencil? })
        })
    }
}

impl Renderbuffer {
    pub(super) fn empty() -> Self {
        Self {
            format: 0,
            width: 0,
            height: 0,
            depth: Vec::new(),
            stencil: Vec::new(),
        }
    }
}
impl Gles {
    pub(super) fn delete_texture(&mut self, name: u32) {
        if name == 0 {
            return;
        }
        let Some(old) = self.textures.remove(&name) else {
            return;
        };
        for unit in 0..4 {
            if self.texture_object(unit, GL_TEXTURE_2D).same(&old) {
                self.bound_texture[unit] = 0;
                self.bound_texture_objects[unit] = None;
            }
            if self.texture_object(unit, GL_TEXTURE_CUBE_MAP).same(&old) {
                self.bound_cube_texture[unit] = 0;
                self.bound_cube_objects[unit] = None;
            }
        }
        if let Some(fb) = self.framebuffers.get_mut(&self.bound_framebuffer) {
            for slot in 0..3 {
                if fb.texture_objects[slot]
                    .as_ref()
                    .is_some_and(|o| o.same(&old))
                {
                    fb.texture_objects[slot] = None;
                    match slot {
                        0 => fb.color = 0,
                        1 => fb.depth_texture = None,
                        _ => fb.stencil_texture = None,
                    }
                }
            }
        }
    }
    pub(super) fn delete_renderbuffer(&mut self, name: u32) {
        if name == 0 {
            return;
        }
        let Some(old) = self.renderbuffers.remove(&name) else {
            return;
        };
        if self.renderbuffer_object().is_some_and(|o| o.same(&old)) {
            self.bound_renderbuffer = 0;
            self.bound_renderbuffer_object = None;
        }
        if let Some(fb) = self.framebuffers.get_mut(&self.bound_framebuffer) {
            for slot in 0..2 {
                if fb.renderbuffer_objects[slot]
                    .as_ref()
                    .is_some_and(|o| o.same(&old))
                {
                    fb.renderbuffer_objects[slot] = None;
                    if slot == 0 {
                        fb.depth = None;
                    } else {
                        fb.stencil = None;
                    }
                }
            }
        }
    }
}
