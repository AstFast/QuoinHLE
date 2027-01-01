use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
struct Entry {
    kind: u16,
    id: u16,
    props: Vec<u8>,
    body: Vec<u8>,
}
struct File {
    entries: Vec<Entry>,
    names: Option<BTreeMap<String, (u16, u16)>>,
}
#[derive(Default)]
pub(super) struct ResFile {
    files: Vec<File>,
}

// Directory entries refer to a sibling list by node index; leaf entries refer to
// a resource by type and id. The string table uses indices, not byte offsets.
fn names(bytes: &[u8]) -> Option<BTreeMap<String, (u16, u16)>> {
    let word = |p: usize| -> Option<u32> {
        Some(u32::from_le_bytes(
            bytes.get(p..p.checked_add(4)?)?.try_into().ok()?,
        ))
    };
    if word(0)? != 1 {
        return None;
    }
    let count = word(4)? as usize;
    if count > 1 << 20 {
        return None;
    }
    let base = count.checked_mul(8)?.checked_add(8)?;
    let strings = bytes.get(base..)?;
    if !strings.ends_with(&[0]) {
        return None;
    }
    let strings: Vec<_> = strings.split(|b| *b == 0).take(65538).collect();
    if strings.len() > 65537 {
        return None;
    }
    let mut result = BTreeMap::new();
    let mut pending = vec![(0usize, String::new())];
    let mut visited = BTreeSet::new();
    while let Some((mut index, prefix)) = pending.pop() {
        loop {
            if index >= count || !visited.insert(index) {
                return None;
            }
            let at = 8 + index * 8;
            let packed = word(at)?;
            let target = word(at + 4)?;
            let kind = (packed >> 16) as u16;
            if kind == 0 {
                if packed != 0 || target != 0 {
                    return None;
                }
                break;
            }
            let name = std::str::from_utf8(strings.get((packed & 0xffff) as usize)?).ok()?;
            if name.is_empty() || name.contains(['.', '/']) {
                return None;
            }
            let path = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}.{name}")
            };
            if path.len() > 4096 || result.insert(path.clone(), (kind, target as u16)).is_some() {
                return None;
            }
            if kind == 0x5001 {
                pending.push((target as usize, path));
            } else if target > u16::MAX as u32 {
                return None;
            }
            index += 1;
        }
    }
    Some(result)
}

impl Runtime {
    fn mp_resource_path(&mut self, args: u32) -> Result<Option<String>, Error> {
        if args == 0 {
            return Ok(None);
        }
        let mut parts = Vec::new();
        // VaListPtrType is a pointer to the caller's va_list cursor on ARM.
        let cursor = self.cpu.mem.read_u32(args)?;
        for i in 0..256u32 {
            let Some(at) = cursor.checked_add(i * 4) else {
                return Ok(None);
            };
            let ptr = self.cpu.mem.read_u32(at)?;
            let next = at
                .checked_add(4)
                .ok_or(HleError::NotAnObject { addr: at })?;
            self.cpu.mem.write_u32(args, next)?;
            if ptr == 0 {
                return Ok(Some(parts.join(".")));
            }
            let text = self.cstring_limited(ptr, 4096)?;
            parts.extend(
                text.split(['.', '/'])
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned),
            );
            if parts.iter().map(String::len).sum::<usize>() > 4096 {
                return Ok(None);
            }
        }
        Ok(None)
    }

    fn mp_find_named(
        &self,
        owner: u32,
        path: &str,
        kind: Option<u16>,
    ) -> Result<(usize, u16, u16), u32> {
        let file = &self.mp.resfiles[&owner];
        if file.files.is_empty() {
            return Err(g::AEE_EBADSTATE);
        }
        let mut supported = false;
        for (index, file) in file.files.iter().enumerate() {
            if let Some(names) = &file.names {
                supported = true;
                if let Some(&(ty, id)) = names.get(path) {
                    if kind.is_none_or(|k| k == ty) {
                        return Ok((index, ty, id));
                    }
                }
            }
        }
        Err(if supported {
            g::AEE_EUNABLETOLOAD
        } else {
            g::AEE_EUNSUPPORTED
        })
    }

    fn mp_find_resource(&self, owner: u32, id: u32, kind: u16) -> Option<Entry> {
        let index = (id >> 16) as usize;
        let files = &self.mp.resfiles.get(&owner)?.files;
        // The high word chooses a search-path starting point, rather than a
        // different numbering scheme for the underlying sixteen-bit resource id.
        files.get(index..)?.iter().find_map(|f| {
            f.entries
                .iter()
                .find(|r| r.kind == kind && r.id == id as u16)
                .cloned()
        })
    }

    fn mp_res_copy(&mut self, entry: &Entry, out: u32, len: u32) -> Result<u32, Error> {
        if len == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        let capacity = self.cpu.mem.read_u32(len)? as usize;
        self.cpu.mem.write_u32(len, entry.body.len() as u32)?;
        if out == u32::MAX || out == 0 {
            return Ok(0);
        }
        if capacity < entry.body.len() {
            return Ok(g::AEE_EBUFFERTOOSMALL);
        }
        self.cpu.mem.write_bytes(out, &entry.body)?;
        Ok(0)
    }

    fn mp_res_source(&mut self, entry: &Entry, out: u32) -> Result<u32, Error> {
        if out == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        self.cpu.mem.write_u32(out, 0)?;
        let buffer = self.cpu.mem.alloc((entry.body.len() as u32).max(1), 4)?;
        self.cpu.mem.write_bytes(buffer, &entry.body)?;
        let free = self.host_fn(HostFn::MpFreeBuffer)?;
        let object =
            match self
                .hle
                .new_object(&mut self.cpu.mem, "IPeek", g::AEECLSID_PEEK, 8, 4, &[])
            {
                Ok(o) => o,
                Err(e) => {
                    self.cpu.mem.free(buffer);
                    return Err(e.into());
                }
            };
        self.mem_sources.insert(
            object,
            MemSource {
                buf: buffer,
                len: entry.body.len() as u32,
                pos: 0,
                free_fn: free,
                free_ctx: buffer,
            },
        );
        self.cpu.mem.write_u32(out, object)?;
        Ok(0)
    }

    fn mp_res_object(&mut self, entry: &Entry, class: u32, out: u32) -> Result<u32, Error> {
        if out == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        self.cpu.mem.write_u32(out, 0)?;
        let Some(shape) = res_object_of(class) else {
            return Ok(g::AEE_ECLASSNOTSUPPORT);
        };
        let object = if shape == ResObject::SoundPlayer {
            if audio::recognises(&entry.body).is_none() {
                return Ok(g::AEE_EINVALIDFORMAT);
            }
            let buffer = self.cpu.mem.alloc(entry.body.len() as u32, 4)?;
            self.cpu.mem.write_bytes(buffer, &entry.body)?;
            let object = match self.hle.new_object(
                &mut self.cpu.mem,
                "ISoundPlayer",
                g::AEECLSID_SOUNDPLAYER,
                8,
                4,
                &[],
            ) {
                Ok(o) => o,
                Err(e) => {
                    self.cpu.mem.free(buffer);
                    return Err(e.into());
                }
            };
            let player = Player {
                input: g::SDT_BUFFER,
                data: buffer,
                size: entry.body.len() as u32,
                media_buffer: buffer,
                ..Default::default()
            };
            self.players.insert(object, player);
            self.note_audio_source(&player);
            object
        } else {
            let Ok(image) = resource::image(&entry.props, &entry.body) else {
                return Ok(g::AEE_EINVALIDFORMAT);
            };
            let bitmap = self.raster(&image)?;
            if shape == ResObject::Bitmap {
                bitmap
            } else {
                let object = self
                    .hle
                    .new_object(&mut self.cpu.mem, "IImage", class, 8, 4, &[])?;
                self.image_parm.insert(
                    object,
                    ImageParm {
                        rop: self.image_default_rop(bitmap),
                        ..Default::default()
                    },
                );
                self.images.insert(object, bitmap);
                object
            }
        };
        self.cpu.mem.write_u32(out, object)?;
        Ok(0)
    }

    pub(super) fn mp_resfile(&mut self, owner: u32, slot: u32) -> Result<u32, Error> {
        if slot == 3 {
            let [name] = self.args()?;
            if name == 0 {
                return Ok(g::AEE_EBADPARM);
            }
            if !self.mp.resfiles[&owner].files.is_empty() {
                return Ok(g::FILE_ERROR + 7);
            }
            let path = self.cstring_limited(name, 16384)?;
            let mut files = Vec::new();
            let mut failure = g::FILE_ERROR + 1;
            for name in path.split(';').take(65536) {
                let file = match self.volume.open(name, g::_OFM_READ) {
                    Ok(f) => f,
                    Err(e) => {
                        failure = e;
                        continue;
                    }
                };
                let bytes = self.volume.read(&file, 64 << 20);
                let Ok(container) = resource::Container::parse(&bytes) else {
                    failure = g::AEE_EINVALIDFORMAT;
                    continue;
                };
                let Ok(resources) = container.all() else {
                    failure = g::AEE_EINVALIDFORMAT;
                    continue;
                };
                let mut tree = None;
                for entry in &resources {
                    if entry.kind == 0x5001 && entry.id == 0 {
                        let Some(parsed) = names(entry.body) else {
                            return Ok(g::AEE_EINVALIDFORMAT);
                        };
                        tree = Some(parsed);
                    }
                }
                let entries = resources
                    .iter()
                    .map(|r| Entry {
                        kind: r.kind,
                        id: r.id,
                        props: r.props.to_vec(),
                        body: r.body.to_vec(),
                    })
                    .collect();
                files.push(File {
                    entries,
                    names: tree,
                });
            }
            if files.is_empty() {
                return Ok(failure);
            }
            self.mp.resfiles.get_mut(&owner).unwrap().files = files;
            return Ok(0);
        }
        if slot == 4 {
            self.mp.resfiles.get_mut(&owner).unwrap().files.clear();
            return Ok(0);
        }
        if self.mp.resfiles[&owner].files.is_empty() {
            return Ok(g::AEE_EBADSTATE);
        }
        match slot {
            5 => {
                let [id, kind, out, len] = self.args()?;
                let Some(entry) = self.mp_find_resource(owner, id, kind as u16) else {
                    return Ok(g::AEE_EUNABLETOLOAD);
                };
                self.mp_res_copy(&entry, out, len)
            }
            6 => {
                let [id, kind, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                let Some(entry) = self.mp_find_resource(owner, id, kind as u16) else {
                    return Ok(g::AEE_EUNABLETOLOAD);
                };
                self.mp_res_source(&entry, out)
            }
            7 => {
                let [id, class, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                let Some(entry) = self.mp_find_resource(owner, id, resource::RESTYPE_IMAGE) else {
                    return Ok(g::AEE_EUNABLETOLOAD);
                };
                self.mp_res_object(&entry, class, out)
            }
            8 | 11 => {
                let [kind, out, args] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                let Some(path) = self.mp_resource_path(args)? else {
                    return Ok(g::AEE_EBADPARM);
                };
                let (file, ty, id) = match self.mp_find_named(owner, &path, Some(kind as u16)) {
                    Ok(found) => found,
                    Err(e) => return Ok(e),
                };
                if slot == 8 {
                    self.cpu
                        .mem
                        .write_u32(out, ((file as u32) << 16) | id as u32)?;
                    Ok(0)
                } else {
                    let Some(entry) =
                        self.mp_find_resource(owner, ((file as u32) << 16) | id as u32, ty)
                    else {
                        return Ok(g::AEE_EUNABLETOLOAD);
                    };
                    self.mp_res_source(&entry, out)
                }
            }
            9 => {
                let [kind, out, len, args] = self.args()?;
                let Some(path) = self.mp_resource_path(args)? else {
                    return Ok(g::AEE_EBADPARM);
                };
                let (file, ty, id) = match self.mp_find_named(owner, &path, Some(kind as u16)) {
                    Ok(found) => found,
                    Err(e) => return Ok(e),
                };
                let Some(entry) =
                    self.mp_find_resource(owner, ((file as u32) << 16) | id as u32, ty)
                else {
                    return Ok(g::AEE_EUNABLETOLOAD);
                };
                self.mp_res_copy(&entry, out, len)
            }
            10 => {
                let [class, out, args] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                let Some(path) = self.mp_resource_path(args)? else {
                    return Ok(g::AEE_EBADPARM);
                };
                let (file, ty, id) = match self.mp_find_named(owner, &path, None) {
                    Ok(found) => found,
                    Err(e) => return Ok(e),
                };
                let Some(entry) =
                    self.mp_find_resource(owner, ((file as u32) << 16) | id as u32, ty)
                else {
                    return Ok(g::AEE_EUNABLETOLOAD);
                };
                self.mp_res_object(&entry, class, out)
            }
            12 => {
                let [out, len, count, args] = self.args()?;
                if self.mp.resfiles[&owner]
                    .files
                    .iter()
                    .all(|f| f.names.is_none())
                {
                    return Ok(g::AEE_EUNSUPPORTED);
                }
                let Some(path) = self.mp_resource_path(args)? else {
                    return Ok(g::AEE_EBADPARM);
                };
                let mut children = BTreeSet::new();
                let prefix = if path.is_empty() {
                    String::new()
                } else {
                    format!("{path}.")
                };
                let mut found = path.is_empty();
                for file in &self.mp.resfiles[&owner].files {
                    if let Some(names) = &file.names {
                        found |= names.contains_key(&path);
                        for name in names.keys() {
                            if let Some(suffix) = name.strip_prefix(&prefix) {
                                if !suffix.is_empty() {
                                    children.insert(suffix.split('.').next().unwrap().to_owned());
                                }
                            }
                        }
                    }
                }
                if !found {
                    return Ok(g::AEE_EUNABLETOLOAD);
                }
                if count != 0 {
                    self.cpu.mem.write_u32(count, children.len() as u32)?;
                }
                let mut data = Vec::new();
                for name in &children {
                    data.extend_from_slice(name.as_bytes());
                    data.push(0);
                }
                if !data.is_empty() {
                    data.push(0);
                }
                if len == 0 {
                    return Ok(0);
                }
                let capacity = self.cpu.mem.read_u32(len)? as usize;
                self.cpu.mem.write_u32(len, data.len() as u32)?;
                if out != 0 {
                    if capacity < data.len() {
                        return Ok(g::AEE_EBADPARM);
                    }
                    self.cpu.mem.write_bytes(out, &data)?;
                }
                Ok(0)
            }
            13 => {
                let [out, args] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let Some(path) = self.mp_resource_path(args)? else {
                    return Ok(g::AEE_EBADPARM);
                };
                let (_, kind, _) = match self.mp_find_named(owner, &path, None) {
                    Ok(found) => found,
                    Err(e) => return Ok(e),
                };
                self.cpu.mem.write_u16(out, kind as u32)?;
                Ok(0)
            }
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mp_resource_tree_validates_indices_siblings_and_cycles() {
        let mut bytes = Vec::new();
        for word in [1, 4, 0x50010001, 2, 0, 0, 0x50000000, 9, 0, 0] {
            bytes.extend_from_slice(&u32::to_le_bytes(word));
        }
        bytes.extend_from_slice(b"Leaf\0Parent\0");
        let tree = names(&bytes).unwrap();
        assert_eq!(tree.get("Parent.Leaf"), Some(&(0x5000, 9)));
        bytes[12..16].copy_from_slice(&0u32.to_le_bytes());
        assert!(names(&bytes).is_none());
        bytes[12..16].copy_from_slice(&999u32.to_le_bytes());
        assert!(names(&bytes).is_none());
    }
}
