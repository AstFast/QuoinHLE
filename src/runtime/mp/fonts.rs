use super::*;

pub(super) struct HFont {
    typeface: u32,
    original: font::Face,
    properties: HashMap<u16, u32>,
}

impl Runtime {
    pub(super) fn mp_drop_font(&mut self, owner: u32) -> Result<(), Error> {
        self.foundry_fonts.remove(&owner);
        if let Some(font) = self.mp.fonts.remove(&owner) {
            if font.typeface != 0 {
                self.mp_invoke(font.typeface, 1, &[])?;
            }
        }
        Ok(())
    }

    fn mp_hfont(
        &mut self,
        typeface: u32,
        face: font::Face,
        size: u32,
        out: u32,
    ) -> Result<u32, Error> {
        let object = self.mp_new(m::HFONT, 0)?;
        if typeface != 0 {
            self.mp_invoke(typeface, 0, &[])?;
        }
        self.mp.fonts.insert(
            object,
            HFont {
                typeface,
                original: face.clone(),
                properties: HashMap::from([
                    (0x1001, 0),
                    (0x1002, 0),
                    (0x1003, 1),
                    (0x1004, 0),
                    (0x1005, 0xffffffff),
                    (0x1006, 0),
                    (0x1007, 0x000000ff),
                    (0x1008, 0),
                    (0x1009, 0x000000ff),
                    (0x100a, 0),
                    (0x100b, 0x000000ff),
                    (0x1010, 0),
                    (0x1011, 0),
                    (0x1064, typeface),
                    (0x1065, size),
                ]),
            },
        );
        self.foundry_fonts.insert(object, face);
        self.cpu.mem.write_u32(out, object)?;
        Ok(0)
    }

    fn mp_resize_font(face: font::Face, size: u32) -> Option<font::Face> {
        match face {
            font::Face::Bbf(ref b) if b.height() == size as u16 => Some(face),
            font::Face::Bbf(b) => b.resized(size as u16).map(|b| font::Face::Bbf(Arc::new(b))),
            font::Face::Builtin(f) => {
                let mut cells = Vec::new();
                for ch in 32..127 {
                    let rows = f.rows(ch);
                    let width = (size * 6 / 8).max(1) as u16;
                    let mut ink = Vec::with_capacity(width as usize * size as usize);
                    for y in 0..size {
                        for x in 0..width as u32 {
                            let sx = x * 6 / width as u32;
                            let sy = y * 8 / size;
                            ink.push(sx < 5 && rows[sy as usize] & (1 << (4 - sx)) != 0);
                        }
                    }
                    cells.push(crate::makebbf::Cell { ch, width, ink });
                }
                let bytes =
                    crate::makebbf::encode_variable(&cells, size as u16, (size / 8) as u16).ok()?;
                bbf::Bbf::parse(&bytes)
                    .ok()
                    .map(|b| font::Face::Bbf(Arc::new(b)))
            }
        }
    }

    pub(super) fn mp_typeface(&mut self, owner: u32, slot: u32) -> Result<u32, Error> {
        let (data, class, size, out) = match slot {
            3 => {
                let [name, offset, len, size, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                if name == 0 || (offset as i32) < 0 || (len as i32) < 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let name =
                    String::from_utf8_lossy(&self.cpu.mem.read_cstr(name, 4096)?).into_owned();
                let mut file = match self.volume.open(&name, g::_OFM_READ) {
                    Ok(f) => f,
                    Err(e) => return Ok(e),
                };
                file.pos = offset;
                let bytes = self
                    .volume
                    .read(&file, if len == 0 { 64 << 20 } else { len });
                if len != 0 && bytes.len() != len as usize {
                    return Ok(g::AEE_EINVALIDFORMAT);
                }
                (Some(bytes), 0, size, out)
            }
            4 => {
                let [ptr, len, size, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                if ptr == 0 || len == 0 || len > 64 << 20 {
                    return Ok(g::AEE_EBADPARM);
                }
                (
                    Some(self.cpu.mem.read_bytes(ptr, len as usize)?),
                    0,
                    size,
                    out,
                )
            }
            5 => {
                let [class, size, out] = self.args()?;
                (None, class, size, out)
            }
            6 => {
                let [mime, size, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                if mime == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let mime =
                    String::from_utf8_lossy(&self.cpu.mem.read_cstr(mime, 1024)?).into_owned();
                let Some(class) = self
                    .handlers
                    .iter()
                    .find(|((iid, name), _)| {
                        *iid == m::IID_HFONT && name.eq_ignore_ascii_case(&mime)
                    })
                    .map(|(_, class)| *class)
                else {
                    return Ok(g::AEE_EUNSUPPORTED);
                };
                (None, class, size, out)
            }
            _ => unreachable!(),
        };
        if out == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        self.cpu.mem.write_u32(out, 0)?;
        if !(4..=128).contains(&size) {
            return Ok(g::AEE_EBADPARM);
        }
        let face = if let Some(bytes) = data {
            if let Ok(b) = bbf::Bbf::parse(&bytes) {
                let Some(face) = Self::mp_resize_font(font::Face::Bbf(Arc::new(b)), size) else {
                    return Ok(g::AEE_EUNSUPPORTED);
                };
                face
            } else {
                let options = crate::makebbf::Options {
                    size: size as u16,
                    ..Default::default()
                };
                let Ok((bytes, _)) = crate::makebbf::from_ttf(&bytes, &options) else {
                    return Ok(g::AEE_EINVALIDFORMAT);
                };
                let b =
                    bbf::Bbf::parse(&bytes).map_err(|_| HleError::NotAnObject { addr: owner })?;
                font::Face::Bbf(Arc::new(b))
            }
        } else {
            let base = self.font_class_faces.get(&class).cloned().or_else(|| {
                FONT_FACES
                    .iter()
                    .find(|(id, _)| *id == class)
                    .and_then(|(_, id)| self.display.face(*id))
            });
            let Some(face) = base.and_then(|f| Self::mp_resize_font(f, size)) else {
                return Ok(g::AEE_EUNSUPPORTED);
            };
            face
        };
        self.mp_hfont(owner, face, size, out)
    }

    pub(super) fn mp_font(&mut self, owner: u32, slot: u32) -> Result<u32, Error> {
        if slot == 6 {
            let [event, prop, value] = self.args()?;
            let prop = prop as u16;
            if !self.mp.fonts[&owner].properties.contains_key(&prop) {
                return Ok(0);
            }
            if event == 0x800 {
                if value == 0 {
                    return Ok(0);
                }
                self.cpu
                    .mem
                    .write_u32(value, self.mp.fonts[&owner].properties[&prop])?;
                return Ok(1);
            }
            if event != 0x801 || matches!(prop, 0x1064 | 0x1065) {
                return Ok(0);
            }
            let valid = match prop {
                0x1001 => value <= 1,
                0x1002 => value == 0,
                0x1003 => value == 1,
                0x1006 | 0x1008 | 0x100a => value <= 2,
                0x1010 => (value as i32).abs_diff(0) <= 128,
                0x1011 => value <= 128,
                _ => true,
            };
            if !valid {
                return Ok(0);
            }
            self.mp
                .fonts
                .get_mut(&owner)
                .unwrap()
                .properties
                .insert(prop, value);
            if prop == 0x1001 {
                let mut face = self.mp.fonts[&owner].original.clone();
                if value == 1 {
                    face = match face {
                        font::Face::Bbf(b) => font::Face::Bbf(Arc::new(b.emboldened())),
                        font::Face::Builtin(mut f) => {
                            f.bold = true;
                            font::Face::Builtin(f)
                        }
                    };
                }
                self.foundry_fonts.insert(owner, face);
            }
            return Ok(1);
        }
        if slot == 5 {
            let [out, len] = self.args()?;
            if out == 0 {
                return Ok(g::AEE_EBADPARM);
            }
            if len != 4 {
                return Ok(g::AEE_EUNSUPPORTED);
            }
            let face = &self.foundry_fonts[&owner];
            self.cpu.mem.write_u16(out, face.ascent())?;
            self.cpu.mem.write_u16(
                out + 2,
                face.descent()
                    .saturating_add(self.mp.fonts[&owner].properties[&0x1011]),
            )?;
            return Ok(0);
        }
        let spacing = self.mp.fonts[&owner].properties[&0x1010] as i32;
        if slot == 4 {
            let [text, count, limit, fits, pixels] = self.args()?;
            if text == 0 || fits == 0 || pixels == 0 {
                return Ok(g::AEE_EBADPARM);
            }
            let units = if (count as i32) < 0 {
                self.wide_units(text)?
            } else {
                if count > 1 << 20 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.read_u16str(text, count as usize)?
            };
            let face = self.foundry_fonts[&owner].clone();
            let mut used = 0i64;
            let mut taken = 0;
            for unit in units {
                let width = face.advance_of_char(
                    self.text_encoding().unit_to_char(unit),
                    self.text_encoding(),
                ) as i64;
                let end = used + if taken > 0 { spacing as i64 } else { 0 } + width;
                if end > limit as i32 as i64 {
                    break;
                }
                used = end.max(0);
                taken += 1;
            }
            self.cpu.mem.write_u32(fits, taken)?;
            self.cpu
                .mem
                .write_u32(pixels, used.min(u32::MAX as i64) as u32)?;
            return Ok(0);
        }
        if slot == 3
            && spacing == 0
            && [0x1006, 0x1008, 0x100a]
                .iter()
                .all(|p| self.mp.fonts[&owner].properties[p] == 0)
        {
            let [bitmap, x, y, text, count, fg, bg, clip, flags] = self.args()?;
            if text == 0 {
                return Ok(g::AEE_EBADPARM);
            }
            return Ok(self.display.draw_hfont_text_into(
                &mut self.cpu.mem,
                &self.foundry_fonts[&owner],
                bitmap,
                text,
                count as i32,
                x as i32,
                y as i32,
                fg,
                bg,
                clip,
                flags,
                self.mp.fonts[&owner].properties[&0x1004],
            )?);
        }
        if slot == 3 {
            let [bitmap, x, y, text, count, fg, bg, clip, flags] = self.args()?;
            if text == 0 {
                return Ok(g::AEE_EBADPARM);
            }
            let units = if (count as i32) < 0 {
                self.wide_units(text)?
            } else {
                if count > 1 << 20 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.read_u16str(text, count as usize)?
            };
            let face = self.foundry_fonts[&owner].clone();
            let properties = self.mp.fonts[&owner].properties.clone();
            let mut left = x as i32;
            self.mp_temp(8, |rt, p| {
                for unit in &units {
                    rt.cpu.mem.write_u16(p, *unit as u32)?;
                    rt.display.draw_hfont_text_into(
                        &mut rt.cpu.mem,
                        &face,
                        bitmap,
                        p,
                        1,
                        left,
                        y as i32,
                        fg,
                        bg,
                        clip,
                        flags,
                        properties[&0x1004],
                    )?;
                    left = left
                        .saturating_add(face.advance_of_char(
                            rt.text_encoding().unit_to_char(*unit),
                            rt.text_encoding(),
                        ) as i32)
                        .saturating_add(spacing);
                }
                let width = left
                    .saturating_sub(x as i32)
                    .saturating_sub(if units.is_empty() { 0 } else { spacing })
                    .max(0);
                let clip = if clip == 0 {
                    rt.display
                        .bitmap(bitmap)
                        .map(|b| crate::display::Rect::whole(b.width, b.height))
                } else {
                    Some(crate::display::Rect::read(&rt.cpu.mem, clip)?)
                };
                if let Some(clip) = clip {
                    for (prop, color, dy) in [
                        (0x1006, 0x1007, face.ascent() as i32),
                        (0x1008, 0x1009, face.ascent() as i32 / 2),
                        (0x100a, 0x100b, 0),
                    ] {
                        for extra in 0..properties[&prop] {
                            let top = (y as i32)
                                .saturating_add(dy)
                                .saturating_add(extra as i32 * 2);
                            if let (Ok(x), Ok(top), Ok(width)) = (
                                i16::try_from(x as i32),
                                i16::try_from(top),
                                i16::try_from(width),
                            ) {
                                if let Some(rect) =
                                    crate::display::Rect::new(x, top, width, 1).clipped(clip)
                                {
                                    rect.write(&mut rt.cpu.mem, p)?;
                                    let native = rt.display.pixel_value(
                                        &rt.cpu.mem,
                                        bitmap,
                                        properties[&color],
                                    )?;
                                    rt.display.fill_rect(
                                        &mut rt.cpu.mem,
                                        bitmap,
                                        p,
                                        native,
                                        g::AEE_RO_COPY,
                                    )?;
                                }
                            }
                        }
                    }
                }
                Ok(0)
            })
        } else {
            unreachable!()
        }
    }
}
