use super::*;
use crate::display::{rgb_to_native, Rect};

#[derive(Clone)]
struct Line {
    start: usize,
    end: usize,
    stops: Vec<(usize, i32)>,
    draw: Vec<u16>,
    width: i32,
}

pub(super) struct Layout {
    text: Vec<u16>,
    lines: Vec<Line>,
    height: i32,
    selection: [usize; 2],
    properties: HashMap<u16, u32>,
    ready: bool,
    mask: Option<u16>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            text: Vec::new(),
            lines: Vec::new(),
            height: 0,
            selection: [0, 0],
            ready: false,
            mask: None,
            properties: HashMap::from([
                (0x152, 0),
                (0x140, 0x000000ff),
                (0x130, 0xffffffff),
                (0x150, 1),
                (0x349, 0x2026),
                (0x173, 0),
                (0x171, 0),
                (0x303, 0),
            ]),
        }
    }
}

// UTF-16 surrogate pairs and CRLF each occupy two units but one caret step.
fn paired_units(a: u16, b: u16) -> bool {
    (0xd800..=0xdbff).contains(&a) && (0xdc00..=0xdfff).contains(&b) || a == 13 && b == 10
}

fn floor_boundary(text: &[u16], index: usize) -> usize {
    if index > 0 && index < text.len() && paired_units(text[index - 1], text[index]) {
        index - 1
    } else {
        index
    }
}

impl Layout {
    fn line_at(&self, index: usize) -> usize {
        self.lines
            .partition_point(|line| line.start <= index)
            .saturating_sub(1)
    }
    fn x_at(&self, line: usize, index: usize) -> i32 {
        self.lines[line]
            .stops
            .iter()
            .take_while(|(p, _)| *p <= index)
            .last()
            .map(|(_, x)| *x)
            .unwrap_or(0)
    }
}

impl Runtime {
    pub(super) fn mp_layout_mask(&mut self, owner: u32, mask: Option<u16>) {
        if let Some(l) = self.mp.layouts.get_mut(&owner) {
            l.mask = mask;
        }
    }

    pub(super) fn mp_drop_layout(&mut self, owner: u32) -> Result<(), Error> {
        if let Some(layout) = self.mp.layouts.remove(&owner) {
            let font = layout.properties[&0x152];
            if font != 0 {
                self.mp_invoke(font, 1, &[])?;
            }
        }
        Ok(())
    }

    pub(super) fn mp_layout_text(&mut self, model: u32) -> Result<(Vec<u16>, [usize; 2]), Error> {
        self.mp_temp(24, |rt, p| {
            let err = rt.mp_invoke(model, 2, &[AEEIID_ITEXTMODEL, p])?;
            if err != 0 {
                return Err(Error::Hle(HleError::NotAnObject { addr: model }));
            }
            let face = rt.cpu.mem.read_u32(p)?;
            let result = (|| -> Result<_, Error> {
                rt.mp_invoke(face, 7, &[p + 4])?;
                let text = rt.cpu.mem.read_u32(p + 4)?;
                let len = rt.cpu.mem.read_u32(p + 8)?;
                if len > 1 << 20 {
                    return Err(Error::Hle(HleError::Mem(Fault::HeapExhausted {
                        want: len.saturating_mul(2),
                    })));
                }
                let mut units = Vec::with_capacity(len as usize);
                for i in 0..len {
                    let at = text
                        .checked_add(i * 2)
                        .ok_or(HleError::NotAnObject { addr: text })?;
                    units.push(rt.cpu.mem.read_u16(at)? as u16);
                }
                Ok((
                    units,
                    [
                        (rt.cpu.mem.read_u32(p + 12)? as usize).min(len as usize),
                        (rt.cpu.mem.read_u32(p + 16)? as usize).min(len as usize),
                    ],
                ))
            })();
            let release = rt.mp_invoke(face, 1, &[]);
            let answer = result?;
            release?;
            Ok(answer)
        })
    }

    pub(super) fn mp_layout_measure(&mut self, font: u32, units: &[u16]) -> Result<i32, Error> {
        if font == 0 {
            let face = self
                .display
                .face(g::AEE_FONT_NORMAL)
                .ok_or(HleError::NotAnObject { addr: 0 })?;
            return Ok(face
                .measure_text(&crate::encoding::utf16_text(units), self.text_encoding())
                .min(i32::MAX as u32) as i32);
        }
        let len = units.len();
        self.mp_temp((len as u32 + 1) * 2 + 8, |rt, p| {
            for (i, unit) in units.iter().enumerate() {
                rt.cpu.mem.write_u16(p + i as u32 * 2, *unit as u32)?;
            }
            let out = p + (len as u32 + 1) * 2;
            let err = rt.mp_invoke(font, 4, &[p, len as u32, g::IFONT_MAXWIDTH, out, out + 4])?;
            if err != 0 {
                return Err(Error::Hle(HleError::NotAnObject { addr: font }));
            }
            Ok((rt.cpu.mem.read_u32(out + 4)? as i32).max(0))
        })
    }

    fn mp_compose_layout(
        &mut self,
        owner: u32,
        model: u32,
        extent: [i32; 2],
        flags: u32,
    ) -> Result<Layout, Error> {
        let (text, mut selection) = self.mp_layout_text(model)?;
        selection.sort_unstable();
        if selection[0] == selection[1] {
            let caret = floor_boundary(&text, selection[0]);
            selection.fill(caret);
        } else {
            selection[0] = floor_boundary(&text, selection[0]);
            if floor_boundary(&text, selection[1]) != selection[1] {
                selection[1] += 1;
            }
        }
        let properties = self.mp.layouts[&owner].properties.clone();
        let font = properties[&0x152];
        let height = if font == 0 {
            self.display
                .face(g::AEE_FONT_NORMAL)
                .map(|f| f.height() as i32)
                .unwrap_or(0)
        } else {
            self.mp_temp(4, |rt, p| {
                let err = rt.mp_invoke(font, 5, &[p, 4])?;
                if err != 0 {
                    return Err(Error::Hle(HleError::NotAnObject { addr: font }));
                }
                Ok((rt.cpu.mem.read_u16(p)? + rt.cpu.mem.read_u16(p + 2)?) as i32)
            })?
        }
        .saturating_add((properties[&0x303] as i32).max(0))
        .max(1);
        let mask = self.mp.layouts[&owner].mask;
        let visual: Vec<_> = text
            .iter()
            .map(|c| {
                if matches!(*c, 10 | 13) {
                    *c
                } else {
                    mask.unwrap_or(*c)
                }
            })
            .collect();
        let mut boundaries = vec![0];
        let mut i = 0;
        while i < text.len() {
            i += if (0xd800..=0xdbff).contains(&text[i])
                && text
                    .get(i + 1)
                    .is_some_and(|v| (0xdc00..=0xdfff).contains(v))
            {
                2
            } else {
                1
            };
            boundaries.push(i);
        }
        let mut prefix = vec![0i64];
        let mut tails = Vec::with_capacity(boundaries.len().saturating_sub(1));
        let default_face = if font == 0 {
            self.display.face(g::AEE_FONT_NORMAL)
        } else {
            None
        };
        for (index, pair) in boundaries.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            let (width, advance) = if matches!(text[a], 10 | 13) {
                (0, 0)
            } else if let Some(face) = &default_face {
                let chars = crate::encoding::utf16_text(&visual[a..b]);
                let advance = chars
                    .chars()
                    .fold(0u32, |sum, c| {
                        sum.saturating_add(face.advance_of_char(c, self.text_encoding()))
                    })
                    .min(i32::MAX as u32) as i32;
                (
                    advance.saturating_sub(face.trailing_leading() as i32),
                    advance,
                )
            } else {
                let width = self.mp_layout_measure(font, &visual[a..b])?;
                let advance = if let Some(&next) = boundaries
                    .get(index + 2)
                    .filter(|_| !text.get(b).is_some_and(|c| matches!(*c, 10 | 13)))
                {
                    self.mp_layout_measure(font, &visual[a..next])?
                        .saturating_sub(self.mp_layout_measure(font, &visual[b..next])?)
                        .max(0)
                } else {
                    width
                };
                (width, advance)
            };
            prefix.push(
                prefix
                    .last()
                    .copied()
                    .unwrap()
                    .saturating_add(advance as i64),
            );
            tails.push(advance.saturating_sub(width));
        }
        let position = |unit: usize| boundaries.partition_point(|p| *p < unit);
        let measured = |a: usize, b: usize| -> i32 {
            let (a, b) = (position(a), position(b));
            if b <= a {
                return 0;
            }
            (prefix[b] - prefix[a] - tails[b - 1] as i64).clamp(0, i32::MAX as i64) as i32
        };
        let caret_x = |a: usize, b: usize| -> i32 {
            (prefix[position(b)] - prefix[position(a)]).clamp(0, i32::MAX as i64) as i32
        };
        let multiline = flags & 0x10000000 != 0;
        let wrap = multiline && extent[0] > 0;
        let mut start = 0;
        let mut lines = Vec::new();
        loop {
            let mut end = start;
            let mut next = start;
            let mut last_word = None;
            while end < text.len() {
                let c = text[end];
                if multiline && matches!(c, 10 | 13) {
                    next = end + 1;
                    if c == 13 && text.get(next) == Some(&10) {
                        next += 1;
                    }
                    break;
                }
                let b = boundaries[boundaries.partition_point(|p| *p <= end)];
                let width = measured(start, b);
                if wrap && width > extent[0] && end > start {
                    if flags & 0x20000000 != 0 {
                        if let Some(word) = last_word {
                            end = word;
                        }
                    }
                    next = end;
                    break;
                }
                end = b;
                next = end;
                if char::from_u32(c as u32).is_some_and(char::is_whitespace) {
                    last_word = Some(end);
                }
            }
            let mut draw_end = end;
            if flags & 0x80000000 != 0 {
                while draw_end > start
                    && char::from_u32(text[draw_end - 1] as u32).is_some_and(char::is_whitespace)
                {
                    draw_end -= 1;
                }
            }
            let mut draw = visual[start..draw_end].to_vec();
            let mut width = measured(start, draw_end);
            if flags & 0x40000000 != 0 && extent[0] > 0 && width > extent[0] {
                let ellipsis = properties[&0x349] as u16;
                let ellipsis_width = self.mp_layout_measure(font, &[ellipsis])?;
                let mut truncation = draw_end;
                while truncation > start
                    && caret_x(start, truncation).saturating_add(ellipsis_width) > extent[0]
                {
                    truncation = boundaries[position(truncation).saturating_sub(1)];
                }
                draw = visual[start..truncation].to_vec();
                draw.push(ellipsis);
                width = caret_x(start, truncation).saturating_add(ellipsis_width);
            }
            let mut stops = Vec::new();
            for boundary in boundaries
                .iter()
                .copied()
                .filter(|p| *p >= start && *p <= end)
            {
                stops.push((boundary, caret_x(start, boundary.min(draw_end)).min(width)));
            }
            lines.push(Line {
                start,
                end,
                stops,
                draw,
                width,
            });
            if next >= text.len() {
                if next > end {
                    lines.push(Line {
                        start: next,
                        end: next,
                        stops: vec![(next, 0)],
                        draw: Vec::new(),
                        width: 0,
                    });
                }
                break;
            }
            start = next;
        }
        Ok(Layout {
            text,
            lines,
            height,
            selection,
            properties,
            ready: true,
            mask,
        })
    }

    pub(super) fn mp_layout(&mut self, owner: u32, slot: u32) -> Result<u32, Error> {
        if slot == 3 {
            let [event, prop, value] = self.args()?;
            let prop = prop as u16;
            if !self.mp.layouts[&owner].properties.contains_key(&prop) {
                return Ok(0);
            }
            if event == 0x800 {
                if value == 0 {
                    return Ok(0);
                }
                let val = self.mp.layouts[&owner].properties[&prop];
                self.cpu.mem.write_u32(value, val)?;
                return Ok(1);
            }
            if event != 0x801 {
                return Ok(0);
            }
            if matches!(prop, 0x171 | 0x173 | 0x303) && (value as i32) < 0 {
                return Ok(0);
            }
            if prop == 0x303 && value > 32767 {
                return Ok(0);
            }
            if prop == 0x152 {
                if value != 0 {
                    self.mp_invoke(value, 0, &[])?;
                }
                let old = self.mp.layouts[&owner].properties[&prop];
                self.mp
                    .layouts
                    .get_mut(&owner)
                    .unwrap()
                    .properties
                    .insert(prop, value);
                if old != 0 {
                    self.mp_invoke(old, 1, &[])?;
                }
            } else {
                self.mp
                    .layouts
                    .get_mut(&owner)
                    .unwrap()
                    .properties
                    .insert(prop, value);
            }
            self.mp.layouts.get_mut(&owner).unwrap().ready = false;
            return Ok(1);
        }
        if slot == 4 || slot == 5 {
            let (model, extent, flags, out) = if slot == 4 {
                let [model, flags, out] = self.args()?;
                (
                    model,
                    [self.mp.layouts[&owner].properties[&0x173] as i32, 0],
                    flags,
                    out,
                )
            } else {
                let [model, ptr, flags] = self.args()?;
                if ptr == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                (
                    model,
                    [
                        self.cpu.mem.read_u32(ptr)? as i32,
                        self.cpu.mem.read_u32(ptr + 4)? as i32,
                    ],
                    flags,
                    0,
                )
            };
            if model == 0 || extent.iter().any(|v| *v < 0) || slot == 4 && out == 0 {
                return Ok(g::AEE_EBADPARM);
            }
            let composed = self.mp_compose_layout(owner, model, extent, flags)?;
            if slot == 4 {
                let width = composed.lines.iter().map(|l| l.width).max().unwrap_or(0);
                let rows = (composed.lines.len() as i32).max(composed.properties[&0x171] as i32);
                let height = rows.saturating_mul(composed.height);
                self.cpu.mem.write_u32(out, width as u32)?;
                self.cpu.mem.write_u32(out + 4, height as u32)?;
            } else {
                self.mp.layouts.insert(owner, composed);
            }
            return Ok(0);
        }
        if !self.mp.layouts[&owner].ready {
            return Ok(g::AEE_EFAILED);
        }
        match slot {
            6 => {
                let [canvas, x, y] = self.args()?;
                self.mp_layout_draw(owner, canvas, x as i32, y as i32)
            }
            7 => {
                let [extent, count] = self.args()?;
                let l = &self.mp.layouts[&owner];
                if extent != 0 {
                    self.cpu.mem.write_u32(
                        extent,
                        l.lines.iter().map(|l| l.width).max().unwrap_or(0) as u32,
                    )?;
                    self.cpu.mem.write_u32(
                        extent + 4,
                        (l.lines.len() as u32).saturating_mul(l.height as u32),
                    )?;
                }
                if count != 0 {
                    self.cpu.mem.write_u32(count, l.lines.len() as u32)?;
                }
                Ok(0)
            }
            8 | 9 => {
                let [index, out] = self.args()?;
                let l = &self.mp.layouts[&owner];
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let value = if slot == 8 {
                    if index as usize > l.text.len() {
                        return Ok(g::AEE_EBADPARM);
                    }
                    l.line_at(index as usize)
                } else {
                    let Some(line) = l.lines.get(index as usize) else {
                        return Ok(g::AEE_EBADPARM);
                    };
                    line.start
                };
                self.cpu.mem.write_u32(out, value as u32)?;
                Ok(0)
            }
            10 => {
                let [index, out] = self.args()?;
                let l = &self.mp.layouts[&owner];
                if out == 0 || index as usize > l.text.len() {
                    return Ok(g::AEE_EBADPARM);
                }
                let line = l.line_at(index as usize);
                let x = l.x_at(line, index as usize);
                let y = (line as i32).saturating_mul(l.height);
                let (Ok(x), Ok(y), Ok(h)) =
                    (i16::try_from(x), i16::try_from(y), i16::try_from(l.height))
                else {
                    return Ok(g::AEE_EBADPARM);
                };
                Rect::new(x, y, 1, h).write(&mut self.cpu.mem, out)?;
                Ok(0)
            }
            11 => {
                let [index, movement, out] = self.args()?;
                let l = &self.mp.layouts[&owner];
                let index = index as usize;
                if out == 0 || index > l.text.len() || movement > 7 {
                    return Ok(g::AEE_EBADPARM);
                }
                let line = l.line_at(index);
                let stops = &l.lines[line].stops;
                let result = match movement {
                    0 | 1 => {
                        let target = if movement == 0 {
                            line.saturating_sub(1)
                        } else {
                            (line + 1).min(l.lines.len() - 1)
                        };
                        let x = l.x_at(line, index);
                        l.lines[target]
                            .stops
                            .iter()
                            .min_by_key(|(_, pos)| (*pos as i64 - x as i64).abs())
                            .map(|(i, _)| *i)
                            .unwrap_or(index)
                    }
                    2 => {
                        if index == 0 {
                            0
                        } else {
                            let mut p = index - 1;
                            if p > 0 && paired_units(l.text[p - 1], l.text[p]) {
                                p -= 1;
                            }
                            p
                        }
                    }
                    3 => {
                        if index == l.text.len() {
                            index
                        } else {
                            index
                                + if l
                                    .text
                                    .get(index + 1)
                                    .is_some_and(|u| paired_units(l.text[index], *u))
                                {
                                    2
                                } else {
                                    1
                                }
                        }
                    }
                    4 => {
                        let mut p = index;
                        while p > 0
                            && char::from_u32(l.text[p - 1] as u32).is_some_and(char::is_whitespace)
                        {
                            p -= 1;
                        }
                        while p > 0
                            && !char::from_u32(l.text[p - 1] as u32)
                                .is_some_and(char::is_whitespace)
                        {
                            p -= 1;
                        }
                        p
                    }
                    5 => {
                        let mut p = index;
                        while p < l.text.len()
                            && !char::from_u32(l.text[p] as u32).is_some_and(char::is_whitespace)
                        {
                            p += 1;
                        }
                        while p < l.text.len()
                            && char::from_u32(l.text[p] as u32).is_some_and(char::is_whitespace)
                        {
                            p += 1;
                        }
                        p
                    }
                    6 => l.lines[line].end,
                    7 => stops.first().map(|(i, _)| *i).unwrap_or(index),
                    _ => unreachable!(),
                };
                self.cpu.mem.write_u32(out, result as u32)?;
                Ok(0)
            }
            12 => {
                let [text, display, offset] = self.args()?;
                let extra = (text as i32).saturating_sub(display as i32).max(0);
                Ok(-(offset as i32).clamp(0, extra) as u32)
            }
            _ => unreachable!(),
        }
    }

    fn mp_layout_draw(&mut self, owner: u32, canvas: u32, x: i32, y: i32) -> Result<u32, Error> {
        let layout = &self.mp.layouts[&owner];
        let (lines, height, props, selection) = (
            layout.lines.clone(),
            layout.height,
            layout.properties.clone(),
            layout.selection,
        );
        let font = props[&0x152];
        self.mp_temp(24, |rt, p| {
            let result = rt.mp_invoke(canvas, 3, &[p])?;
            if result != 0 {
                return Ok(result);
            }
            let bitmap = rt.cpu.mem.read_u32(p)?;
            if bitmap == 0 {
                return Ok(g::AEE_EBADSTATE);
            }
            let result = rt.mp_invoke(canvas, 5, &[p + 4])?;
            if result != 0 {
                return Ok(result);
            }
            let clip = Rect::read(&rt.cpu.mem, p + 4)?;
            for (row, line) in lines.iter().enumerate() {
                let top = y.saturating_add((row as i32).saturating_mul(height));
                if top >= clip.y as i32 + clip.dy as i32 {
                    break;
                }
                if top.saturating_add(height) <= clip.y as i32 {
                    continue;
                }
                let a =
                    (selection[0].clamp(line.start, line.end) - line.start).min(line.draw.len());
                let b =
                    (selection[1].clamp(line.start, line.end) - line.start).min(line.draw.len());
                let x_at = |offset: usize| {
                    line.stops
                        .iter()
                        .take_while(|(i, _)| *i <= line.start + offset)
                        .last()
                        .map(|(_, x)| *x)
                        .unwrap_or(0)
                };
                let mut cuts = vec![0, a, b, line.draw.len()];
                cuts.sort_unstable();
                cuts.dedup();
                for run in cuts.windows(2) {
                    let (start, end) = (run[0], run[1]);
                    if start == end {
                        continue;
                    }
                    let selected = start >= a && end <= b && a != b;
                    let left = x.saturating_add(x_at(start));
                    let fg = rgb_to_native(props[&0x140]);
                    let bg = rgb_to_native(props[&0x130]);
                    let mut flags = if props[&0x150] != 0 {
                        g::IDF_TEXT_TRANSPARENT
                    } else {
                        0
                    };
                    if selected {
                        let width = x_at(end).saturating_sub(x_at(start));
                        let rx = left.max(clip.x as i32);
                        let ry = top.max(clip.y as i32);
                        let right =
                            (left as i64 + width as i64).min(clip.x as i64 + clip.dx as i64);
                        let bottom =
                            (top as i64 + height as i64).min(clip.y as i64 + clip.dy as i64);
                        if right > rx as i64 && bottom > ry as i64 {
                            let rect = Rect::new(
                                rx as i16,
                                ry as i16,
                                (right - rx as i64) as i16,
                                (bottom - ry as i64) as i16,
                            );
                            rect.write(&mut rt.cpu.mem, p + 12)?;
                            rt.display.fill_rect(
                                &mut rt.cpu.mem,
                                bitmap,
                                p + 12,
                                fg,
                                g::AEE_RO_COPY,
                            )?;
                        }
                        flags |= g::IDF_TEXT_INVERTED | g::IDF_TEXT_TRANSPARENT;
                    }
                    let units = &line.draw[start..end];
                    let result = rt.mp_temp((units.len() as u32 + 1) * 2, |rt, text| {
                        for (i, c) in units.iter().enumerate() {
                            rt.cpu.mem.write_u16(text + i as u32 * 2, *c as u32)?;
                        }
                        if font == 0 {
                            let face = rt
                                .display
                                .face(g::AEE_FONT_NORMAL)
                                .ok_or(HleError::NotAnObject { addr: 0 })?;
                            Ok(rt.display.draw_text_into(
                                &mut rt.cpu.mem,
                                &face,
                                bitmap,
                                text,
                                units.len() as i32,
                                left,
                                top,
                                fg,
                                bg,
                                p + 4,
                                flags,
                            )?)
                        } else {
                            rt.mp_invoke(
                                font,
                                3,
                                &[
                                    bitmap,
                                    left as u32,
                                    top as u32,
                                    text,
                                    units.len() as u32,
                                    fg,
                                    bg,
                                    p + 4,
                                    flags,
                                ],
                            )
                        }
                    })?;
                    if result != 0 {
                        return Ok(result);
                    }
                }
            }
            Ok(0)
        })
    }
}
