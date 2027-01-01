use super::*;

impl Runtime {
    pub(in crate::runtime) fn mp_rich_view(&mut self, owner: u32, out: u32) -> Result<u32, Error> {
        if out == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        self.mp.instances.entry(owner).or_insert_with(|| Instance {
            class: AEECLSID_TEXT_MODEL,
            faces: HashMap::from([(abi::TEXTMODEL_IFACE, owner)]),
            listeners: Vec::new(),
        });
        self.mp.owners.insert(owner, owner);
        self.mp.rich.entry(owner).or_default();
        let face = self.mp_view(owner, m::RICH)?;
        self.hle.change_refs(&mut self.cpu.mem, owner, 1)?;
        self.cpu.mem.write_u32(out, face)?;
        Ok(0)
    }

    pub(in crate::runtime) fn mp_drop_rich(&mut self, owner: u32) {
        if let Some(tags) = self.mp.rich.remove(&owner) {
            for tag in tags {
                self.cpu.mem.free(tag.guest);
            }
        }
    }

    pub(in crate::runtime) fn mp_edit_tags(
        &mut self,
        owner: u32,
        start: usize,
        end: usize,
        inserted: usize,
    ) {
        if let Some(tags) = self.mp.rich.get_mut(&owner) {
            let old: Vec<_> = tags.iter().map(|t| t.guest).collect();
            markup::replace(tags, start, end, inserted);
            for name in old {
                if !tags.iter().any(|t| t.guest == name) {
                    self.cpu.mem.free(name);
                }
            }
        }
    }

    fn mp_tag_name(&mut self, tag: &mut markup::Tag) -> Result<(), Error> {
        let bytes = tag
            .name
            .len()
            .checked_add(1)
            .and_then(|n| n.checked_mul(2))
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(HleError::Mem(Fault::HeapExhausted { want: u32::MAX }))?;
        let ptr = self.cpu.mem.alloc(bytes, 2)?;
        for (i, ch) in tag.name.iter().chain(std::iter::once(&0)).enumerate() {
            self.cpu.mem.write_u16(ptr + i as u32 * 2, *ch as u32)?;
        }
        tag.guest = ptr;
        Ok(())
    }

    pub(super) fn mp_rich(&mut self, owner: u32, slot: u32) -> Result<u32, Error> {
        match slot {
            3 | 4 => {
                let [arg] = self.args()?;
                self.mp_invoke(owner, slot, &[arg])
            }
            5 => {
                let [out, size] = self.args()?;
                if size == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let cap = self.cpu.mem.read_u32(size)? as i32;
                if cap < 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let model = &self.text_models[&owner];
                let text = markup::serialize(
                    &model.text,
                    self.mp.rich.get(&owner).map(Vec::as_slice).unwrap_or(&[]),
                );
                let required = (text.len() + 1) * 2;
                if out != 0 && cap >= 2 {
                    let count = text.len().min(cap as usize / 2 - 1);
                    for (i, c) in text[..count].iter().enumerate() {
                        self.cpu.mem.write_u16(out + i as u32 * 2, *c as u32)?;
                    }
                    self.cpu.mem.write_u16(out + count as u32 * 2, 0)?;
                }
                self.cpu.mem.write_u32(size, required as u32)?;
                Ok(0)
            }
            6 => {
                let [ptr, count] = self.args()?;
                let input = if (count as i32) < 0 {
                    if ptr == 0 {
                        return Ok(g::AEE_EBADPARM);
                    }
                    self.wide_units(ptr)?
                } else {
                    if count > 0x7fff || ptr == 0 && count != 0 {
                        return Ok(g::AEE_EBADPARM);
                    }
                    let mut v = Vec::with_capacity(count as usize);
                    for i in 0..count {
                        v.push(self.cpu.mem.read_u16(ptr + i * 2)? as u16);
                    }
                    v
                };
                let Ok((plain, mut tags)) = markup::parse(&input) else {
                    return Ok(g::AEE_EFAILED);
                };
                for i in 0..tags.len() {
                    if let Err(error) = self.mp_tag_name(&mut tags[i]) {
                        for tag in &tags {
                            self.cpu.mem.free(tag.guest);
                        }
                        return match error {
                            Error::Hle(HleError::Mem(Fault::HeapExhausted { .. })) => {
                                Ok(g::AEE_ENOMEMORY)
                            }
                            _ => Err(error),
                        };
                    }
                }
                let guest = match self.cpu.mem.alloc((plain.len() as u32 + 1) * 2, 2) {
                    Ok(p) => p,
                    Err(_) => {
                        for tag in tags {
                            self.cpu.mem.free(tag.guest);
                        }
                        return Ok(g::AEE_ENOMEMORY);
                    }
                };
                for (i, c) in plain.iter().chain(std::iter::once(&0)).enumerate() {
                    self.cpu.mem.write_u16(guest + i as u32 * 2, *c as u32)?;
                }
                self.mp_drop_rich(owner);
                self.mp.rich.insert(owner, tags);
                let model = self.text_models.get_mut(&owner).unwrap();
                let old_guest = model.guest;
                model.guest = guest;
                model.guest_cap = plain.len() as u32 + 1;
                model.text = plain;
                model.sel_start = model.sel_start.clamp(0, model.text.len() as i32);
                model.sel_end = model
                    .sel_end
                    .clamp(model.sel_start, model.text.len() as i32);
                self.cpu.mem.free(old_guest);
                self.textmodel_announce(owner, EVT_MDL_TEXT_CHANGE, 0)?;
                Ok(0)
            }
            7 => {
                let [ptr] = self.args()?;
                if ptr == 0 {
                    return Ok(g::AEE_EFAILED);
                }
                let start = self.cpu.mem.read_u32(ptr)? as i32;
                let length = self.cpu.mem.read_u32(ptr + 4)? as i32;
                let n = self.cpu.mem.read_u32(ptr + 8)? as i32;
                let name = self.cpu.mem.read_u32(ptr + 12)?;
                if start < 0
                    || length <= 0
                    || n <= 0
                    || n > 4096
                    || name == 0
                    || (start as usize)
                        .checked_add(length as usize)
                        .is_none_or(|end| end > self.text_models[&owner].text.len())
                {
                    return Ok(g::AEE_EBADPARM);
                }
                let mut units = Vec::with_capacity(n as usize);
                for i in 0..n as u32 {
                    units.push(self.cpu.mem.read_u16(name + i * 2)? as u16);
                }
                if units
                    .iter()
                    .any(|c| [0, b'[' as u16, b']' as u16].contains(c))
                {
                    return Ok(g::AEE_EBADPARM);
                }
                let mut tag = markup::Tag {
                    start: start as usize,
                    length: length as usize,
                    name: units,
                    guest: 0,
                };
                self.mp_tag_name(&mut tag)?;
                let tags = self.mp.rich.entry(owner).or_default();
                tags.push(tag);
                tags.sort_by_key(|t| t.start);
                Ok(0)
            }
            8 => Ok(self.mp.rich.get(&owner).map(Vec::len).unwrap_or(0) as u32),
            9 => {
                let [index, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EFAILED);
                }
                let Some(tag) = self.mp.rich.get(&owner).and_then(|t| t.get(index as usize)) else {
                    return Ok(g::AEE_EBADPARM);
                };
                let words = [
                    tag.start as u32,
                    tag.length as u32,
                    tag.name.len() as u32,
                    tag.guest,
                ];
                for (i, value) in words.iter().enumerate() {
                    self.cpu.mem.write_u32(out + i as u32 * 4, *value)?;
                }
                Ok(0)
            }
            10 => {
                let [index] = self.args()?;
                let tags = self.mp.rich.entry(owner).or_default();
                if index as usize >= tags.len() {
                    return Ok(g::AEE_EBADPARM);
                }
                let tag = tags.remove(index as usize);
                self.cpu.mem.free(tag.guest);
                Ok(0)
            }
            11 => {
                self.mp_drop_rich(owner);
                self.mp.rich.insert(owner, Vec::new());
                Ok(0)
            }
            _ => unreachable!(),
        }
    }
}
