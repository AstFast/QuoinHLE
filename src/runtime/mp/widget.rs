use super::*;
use crate::display::{rgb_to_native, Rect};

#[derive(Clone, Copy, Default)]
struct Handler {
    function: u32,
    context: u32,
    free: u32,
}

#[derive(Clone, Copy)]
struct Child {
    object: u32,
    x: i32,
    y: i32,
    visible: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Cell {
    kind: u16,
    value: u16,
    before: u16,
    after: u16,
}

pub(super) struct Widget {
    family: usize,
    extent: [i32; 2],
    parent: u32,
    handler: Handler,
    model: u32,
    listener: u32,
    focus: bool,
    focused: u32,
    layout: bool,
    properties: HashMap<u16, u32>,
    children: Vec<Child>,
    rows: Vec<Cell>,
    cols: Vec<Cell>,
    canvas: u32,
    bounds: Rect,
    scale: Option<[i32; 2]>,
    text_layout: u32,
}

impl Runtime {
    pub(super) fn mp_temp<T>(
        &mut self,
        size: u32,
        body: impl FnOnce(&mut Self, u32) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let ptr = self.cpu.mem.alloc(size, 4)?;
        let answer = body(self, ptr);
        self.cpu.mem.free(ptr);
        answer
    }

    pub(super) fn mp_init_widget(
        &mut self,
        owner: u32,
        class: u32,
        family: usize,
    ) -> Result<(), Error> {
        let base = self.host_fn(HostFn::MpWidgetBaseEvent)?;
        let listener = self.cpu.mem.alloc(24, 4)?;
        self.cpu.mem.write_bytes(listener, &[0; 24])?;
        let changed = self.host_fn(HostFn::MpWidgetChanged)?;
        self.cpu
            .mem
            .write_u32(listener + model_listener::PFN, changed)?;
        self.cpu
            .mem
            .write_u32(listener + model_listener::DATA, owner)?;
        let properties = HashMap::from([
            (0x100, 0),
            (0x110, 0),
            (0x120, 0),
            (0x130, 0xffffffff),
            (0x140, 0x000000ff),
            (0x150, 1),
            (0x151, 0),
            (0x152, 0),
            (0x154, 0),
            (0x155, 0),
            (0x157, 0),
        ]);
        self.mp.widgets.insert(
            owner,
            Widget {
                family,
                extent: [0, 0],
                parent: 0,
                handler: Handler {
                    function: base,
                    context: owner,
                    free: 0,
                },
                model: 0,
                listener,
                focus: false,
                focused: 0,
                layout: true,
                properties,
                children: Vec::new(),
                rows: Vec::new(),
                cols: Vec::new(),
                canvas: 0,
                bounds: Rect::EMPTY,
                scale: None,
                text_layout: 0,
            },
        );
        if family != m::WIDGET {
            self.mp_view(owner, m::WIDGET)?;
        }
        if family == m::WIDGET {
            let model = self.mp_temp(4, |rt, out| {
                match class {
                    0x010551e6 => rt.create_textmodel(out)?,
                    0x01054a86 => rt.create_interfacemodel(out)?,
                    _ => rt.create_valuemodel(out)?,
                };
                Ok(rt.cpu.mem.read_u32(out)?)
            })?;
            self.mp.widgets.get_mut(&owner).unwrap().model = model;
            self.mp_invoke(model, 3, &[listener])?;
            if class == 0x010551e6 {
                let layout = self.mp_new(m::LAYOUT, 0x0103bd08)?;
                self.mp
                    .layouts
                    .insert(layout, super::layout::Layout::default());
                let widget = self.mp.widgets.get_mut(&owner).unwrap();
                widget.text_layout = layout;
                widget.properties.insert(0x153, 0);
                widget.properties.insert(0x227, 42);
                widget.properties.insert(0x100, 1);
                widget.properties.insert(0x120, 2);
                widget.properties.insert(0x150, 0);
            }
        }
        Ok(())
    }

    pub(super) fn mp_widget_qi(&mut self, owner: u32, iid: u32, out: u32) -> Result<u32, Error> {
        let family = self.mp.widgets[&owner].family;
        let index = match iid {
            x if x == g::AEEIID_IQI => Some(family),
            m::IID_WIDGET => Some(m::WIDGET),
            m::IID_HANDLER => Some(m::HANDLER),
            m::IID_CONTAINER if family != m::WIDGET => Some(m::CONTAINER),
            m::IID_XY if family == m::XY || family == m::ROOT => Some(m::XY),
            m::IID_GRID if family == m::GRID => Some(m::GRID),
            m::IID_ROOT if family == m::ROOT => Some(m::ROOT),
            _ => None,
        };
        let Some(index) = index else {
            self.cpu.mem.write_u32(out, 0)?;
            return Ok(g::AEE_ECLASSNOTSUPPORT);
        };
        let face = self.mp_view(owner, index)?;
        self.cpu.mem.write_u32(out, face)?;
        self.hle.change_refs(&mut self.cpu.mem, owner, 1)?;
        Ok(0)
    }

    pub(super) fn mp_drop_widget(&mut self, owner: u32) -> Result<(), Error> {
        let Some(widget) = self.mp.widgets.remove(&owner) else {
            return Ok(());
        };
        self.timers.retain(|timer| {
            !(timer.user == owner && self.host_fns.get(&timer.pfn) == Some(&HostFn::MpRedraw))
        });
        let cancel = self
            .cpu
            .mem
            .read_u32(widget.listener + model_listener::CANCEL)?;
        if cancel != 0 {
            self.call_guest(cancel, &[widget.listener])?;
        }
        self.cpu.mem.free(widget.listener);
        if widget.model != 0 {
            self.mp_invoke(widget.model, 1, &[])?;
        }
        if widget.canvas != 0 {
            self.mp_invoke(widget.canvas, 1, &[])?;
        }
        let font = widget.properties[&0x152];
        if font != 0 {
            self.mp_invoke(font, 1, &[])?;
        }
        if widget.text_layout != 0 {
            self.mp_invoke(widget.text_layout, 1, &[])?;
        }
        for child in widget.children {
            self.mp_invoke(child.object, 9, &[0])?;
            self.mp_invoke(child.object, 1, &[])?;
        }
        if widget.handler.free != 0 {
            self.call_guest(widget.handler.free, &[widget.handler.context])?;
        }
        Ok(())
    }

    pub(in crate::runtime) fn mp_widget_changed(&mut self) -> Result<u32, Error> {
        let owner = self.cpu.r[0];
        self.mp_invalidate(owner)?;
        Ok(0)
    }

    pub(in crate::runtime) fn mp_widget_base_event(&mut self) -> Result<u32, Error> {
        let (owner, event, wp, dp) = (
            self.cpu.r[0],
            self.cpu.r[1] as u16,
            self.cpu.r[2] as u16,
            self.cpu.r[3],
        );
        if !self.mp.widgets.contains_key(&owner) {
            return Ok(0);
        }
        if self.mp.widgets[&owner].family != m::WIDGET {
            if let Some(result) = self.mp_container_event(owner, event, wp, dp)? {
                return Ok(result);
            }
        }
        if self.mp.instances[&owner].class == 0x010551e6
            && matches!(event as u32, g::EVT_CHAR | g::EVT_UPDATECHAR | g::EVT_KEY)
        {
            return self.mp_text_widget_event(owner, event as u32, wp as u32);
        }
        match event {
            0x700 => {
                self.mp.widgets.get_mut(&owner).unwrap().focus = wp != 0;
                self.mp_invalidate(owner)?;
                Ok(1)
            }
            0x701 | 0x702 => {
                if dp == 0 {
                    return Ok(0);
                }
                let w = &self.mp.widgets[&owner];
                let value = if event == 0x701 {
                    w.focus
                } else {
                    w.family != m::WIDGET
                        || self.mp.instances[&owner].class == 0x01053c8b
                        || self.mp.instances[&owner].class == 0x010551e6
                };
                self.cpu.mem.write_u8(dp, value as u8)?;
                Ok(1)
            }
            0x800 => {
                if dp == 0 {
                    return Ok(0);
                }
                let w = &self.mp.widgets[&owner];
                if wp == 0x600 {
                    let prop = self.cpu.mem.read_u32(dp)?;
                    let size = self.cpu.mem.read_u32(dp + 4)?;
                    let out = self.cpu.mem.read_u32(dp + 8)?;
                    if out == 0 || self.mp.instances[&owner].class != 0x01054a86 {
                        return Ok(0);
                    }
                    let scale = w.scale.unwrap_or(w.extent);
                    match (prop, size) {
                        (0x010962bd, 8) => {
                            self.cpu.mem.write_u32(out, scale[0] as u32)?;
                            self.cpu.mem.write_u32(out + 4, scale[1] as u32)?;
                        }
                        (0x01045780, 4) => self.cpu.mem.write_u32(out, scale[0] as u32)?,
                        (0x01045781, 4) => self.cpu.mem.write_u32(out, scale[1] as u32)?,
                        _ => return Ok(0),
                    }
                    return Ok(1);
                }
                let val = match wp {
                    0x169 if w.family == m::GRID => Some(w.rows.len() as u32),
                    0x170 if w.family == m::GRID => Some(w.cols.len() as u32),
                    _ => w.properties.get(&wp).copied(),
                };
                if let Some(val) = val {
                    self.cpu.mem.write_u32(dp, val)?;
                    Ok(1)
                } else {
                    Ok(0)
                }
            }
            0x801 => {
                if wp == 0x600 && dp != 0 {
                    let prop = self.cpu.mem.read_u32(dp)?;
                    let size = self.cpu.mem.read_u32(dp + 4)?;
                    let value = self.cpu.mem.read_u32(dp + 8)?;
                    if prop != 0x010962bd
                        || size != 8
                        || value == 0
                        || self.mp.instances[&owner].class != 0x01054a86
                    {
                        return Ok(0);
                    }
                    let scale = [
                        self.cpu.mem.read_u32(value)? as i32,
                        self.cpu.mem.read_u32(value + 4)? as i32,
                    ];
                    if scale.iter().any(|n| *n < 0 || *n > i16::MAX as i32) {
                        return Ok(0);
                    }
                    self.mp.widgets.get_mut(&owner).unwrap().scale = Some(scale);
                    self.mp_invalidate(owner)?;
                    return Ok(1);
                }
                if !self.mp.widgets[&owner].properties.contains_key(&wp) {
                    return Ok(0);
                }
                // Scalar properties carry the value directly in dwParam, never a pointer to it.
                if matches!(wp, 0x100 | 0x120) && dp > i16::MAX as u32 {
                    return Ok(0);
                }
                if wp == 0x157 && dp > 255 {
                    return Ok(0);
                }
                if wp == 0x153 && dp & !0x1f != 0 {
                    return Ok(0);
                }
                if wp == 0x152 {
                    if dp != 0 {
                        self.mp_invoke(dp, 0, &[])?;
                    }
                    let old = self.mp.widgets[&owner].properties[&wp];
                    self.mp
                        .widgets
                        .get_mut(&owner)
                        .unwrap()
                        .properties
                        .insert(wp, dp);
                    if old != 0 {
                        self.mp_invoke(old, 1, &[])?;
                    }
                    self.mp_invalidate(owner)?;
                    return Ok(1);
                }
                self.mp
                    .widgets
                    .get_mut(&owner)
                    .unwrap()
                    .properties
                    .insert(wp, dp);
                self.mp_invalidate(owner)?;
                Ok(1)
            }
            0x802 => {
                self.mp.widgets.get_mut(&owner).unwrap().layout = wp != 0;
                if wp != 0 {
                    self.mp_grid_layout(owner)?;
                }
                Ok(1)
            }
            0x900 => {
                let (prop, sign, absolute) = match wp {
                    104 => (0x155, 1, true),
                    105 => (0x155, -1, false),
                    106 => (0x155, 1, false),
                    114 => (0x154, 1, true),
                    115 => (0x154, -1, false),
                    116 => (0x154, 1, false),
                    _ => return Ok(0),
                };
                let old = self.mp.widgets[&owner].properties[&prop] as i32;
                let next = if absolute {
                    dp as i32
                } else {
                    old.saturating_add((dp as i32).saturating_mul(sign))
                };
                self.mp
                    .widgets
                    .get_mut(&owner)
                    .unwrap()
                    .properties
                    .insert(prop, next as u32);
                self.mp_invalidate(owner)?;
                Ok(1)
            }
            0x901 => {
                if dp == 0 {
                    return Ok(0);
                }
                let x = self.cpu.mem.read_u32(dp)? as i32;
                let y = self.cpu.mem.read_u32(dp + 4)? as i32;
                let [w, h] = self.mp.widgets[&owner].extent;
                self.cpu
                    .mem
                    .write_u8(dp + 8, (x >= 0 && y >= 0 && x < w && y < h) as u8)?;
                Ok(1)
            }
            _ => Ok(0),
        }
    }

    fn mp_container_event(
        &mut self,
        owner: u32,
        event: u16,
        _wp: u16,
        dp: u32,
    ) -> Result<Option<u32>, Error> {
        let focused = self.mp.widgets[&owner].focused;
        match event {
            e if focused != 0 && (matches!(e, 0x100..=0x104) || e as u32 == g::EVT_UPDATECHAR) => {
                Ok(Some(self.mp_invoke(
                    focused,
                    3,
                    &[event as u32, _wp as u32, dp],
                )?))
            }
            0x713 => {
                if dp == 0 {
                    return Ok(Some(0));
                }
                self.cpu.mem.write_u32(dp, focused)?;
                if focused != 0 {
                    self.mp_invoke(focused, 0, &[])?;
                }
                Ok(Some(1))
            }
            0x711 | 0x712 => {
                let direction = if event == 0x712 { 0 } else { dp };
                if direction > 4 {
                    return Ok(Some(0));
                }
                let children = self.mp.widgets[&owner].children.clone();
                let mut available = Vec::new();
                self.mp_temp(4, |rt, p| {
                    for child in &children {
                        if child.visible {
                            rt.cpu.mem.write_u32(p, 0)?;
                            rt.mp_invoke(child.object, 3, &[0x702, 0, p])?;
                            if rt.cpu.mem.read_u8(p)? != 0 {
                                available.push(child.object);
                            }
                        }
                    }
                    Ok(())
                })?;
                let position = available.iter().position(|object| *object == focused);
                let next = match direction {
                    0 => 0,
                    1 => available.first().copied().unwrap_or(0),
                    2 => available.last().copied().unwrap_or(0),
                    3 => position
                        .and_then(|i| available.get(i + 1))
                        .or_else(|| {
                            if position.is_none() {
                                available.first()
                            } else {
                                None
                            }
                        })
                        .copied()
                        .unwrap_or(0),
                    4 => position
                        .and_then(|i| i.checked_sub(1))
                        .and_then(|i| available.get(i))
                        .or_else(|| {
                            if position.is_none() {
                                available.last()
                            } else {
                                None
                            }
                        })
                        .copied()
                        .unwrap_or(0),
                    _ => 0,
                };
                if direction != 0 && next == 0 {
                    return Ok(Some(0));
                }
                self.mp.widgets.get_mut(&owner).unwrap().focused = next;
                if focused != 0 && focused != next {
                    self.mp_invoke(focused, 3, &[0x700, 0, 0])?;
                }
                if next != 0 {
                    self.mp_invoke(next, 3, &[0x700, 1, 0])?;
                }
                Ok(Some(1))
            }
            0x714 => {
                if dp == 0 {
                    return Ok(Some(0));
                }
                let callback = self.cpu.mem.read_u32(dp)?;
                let context = self.cpu.mem.read_u32(dp + 4)?;
                let depth = self.cpu.mem.read_u16(dp + 8)?;
                if callback == 0 {
                    return Ok(Some(0));
                }
                let root = self.mp_view(owner, m::WIDGET)?;
                let mut queue = vec![(root, 0u32)];
                let mut seen = std::collections::HashSet::new();
                while let Some((object, level)) = queue.pop() {
                    if !seen.insert(object) {
                        continue;
                    }
                    if self.call_guest(callback, &[context, object])? == 0 {
                        return Ok(Some(0));
                    }
                    if depth != 0 && level + 1 >= depth {
                        continue;
                    }
                    if let Some(id) = self.mp.owners.get(&object).copied() {
                        if let Some(widget) = self.mp.widgets.get(&id) {
                            queue.extend(
                                widget.children.iter().rev().map(|c| (c.object, level + 1)),
                            );
                        }
                    }
                }
                Ok(Some(1))
            }
            _ => Ok(None),
        }
    }

    fn mp_text_widget_event(&mut self, owner: u32, event: u32, code: u32) -> Result<u32, Error> {
        if !self.mp.widgets[&owner].focus {
            return Ok(0);
        }
        let model = self.mp.widgets[&owner].model;
        if model == 0 {
            return Ok(0);
        }
        self.mp_temp(32, |rt, p| {
            let err = rt.mp_invoke(model, 2, &[AEEIID_ITEXTMODEL, p])?;
            if err != 0 {
                return Ok(0);
            }
            let face = rt.cpu.mem.read_u32(p)?;
            let answer = (|| -> Result<u32, Error> {
                rt.mp_invoke(face, 7, &[p + 4])?;
                let ptr = rt.cpu.mem.read_u32(p + 4)?;
                let len = rt.cpu.mem.read_u32(p + 8)? as usize;
                if len > 1 << 20 {
                    return Ok(0);
                }
                let start = (rt.cpu.mem.read_u32(p + 12)? as usize).min(len);
                let end = (rt.cpu.mem.read_u32(p + 16)? as usize).clamp(start, len);
                let bytes = rt.cpu.mem.read_bytes(ptr, len * 2)?;
                let text: Vec<u16> = bytes
                    .chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect();
                let back = |at: usize| -> usize {
                    if at == 0 {
                        0
                    } else if at > 1
                        && (0xdc00..=0xdfff).contains(&text[at - 1])
                        && (0xd800..=0xdbff).contains(&text[at - 2])
                    {
                        at - 2
                    } else {
                        at - 1
                    }
                };
                if (event == g::EVT_KEY && code == g::AVK_CLR)
                    || (matches!(event, g::EVT_CHAR | g::EVT_UPDATECHAR) && code == 8)
                {
                    rt.mp_invoke(
                        face,
                        8,
                        &[
                            if start == end { back(start) } else { start } as u32,
                            end as u32,
                        ],
                    )?;
                    rt.mp_invoke(face, 5, &[0, 0])?;
                    return Ok(1);
                }
                if matches!(event, g::EVT_CHAR | g::EVT_UPDATECHAR) {
                    if code == 0
                        || matches!(code, 10 | 13)
                            && rt.mp.widgets[&owner].properties[&0x153] & 1 == 0
                    {
                        return Ok(0);
                    }
                    rt.cpu.mem.write_u16(p + 20, code)?;
                    let err = rt.mp_invoke(face, 5, &[p + 20, 1])?;
                    if err != 0 {
                        return Ok(0);
                    }
                    if event == g::EVT_UPDATECHAR {
                        rt.mp_invoke(face, 8, &[start as u32, start as u32 + 1])?;
                    }
                    return Ok(1);
                }
                let next = match code {
                    g::AVK_LEFT => {
                        if start != end {
                            start
                        } else {
                            back(start)
                        }
                    }
                    g::AVK_RIGHT => {
                        if start != end {
                            end
                        } else if end < len {
                            end + if (0xd800..=0xdbff).contains(&text[end])
                                && text
                                    .get(end + 1)
                                    .is_some_and(|u| (0xdc00..=0xdfff).contains(u))
                            {
                                2
                            } else {
                                1
                            }
                        } else {
                            end
                        }
                    }
                    g::AVK_UP | g::AVK_DOWN
                        if rt.mp.widgets[&owner].properties[&0x153] & 2 != 0 =>
                    {
                        let layout = rt.mp_compose_text_widget(owner, p + 20)?;
                        let err = rt.mp_invoke(
                            layout,
                            11,
                            &[end as u32, if code == g::AVK_UP { 0 } else { 1 }, p + 20],
                        )?;
                        if err != 0 {
                            return Ok(0);
                        }
                        rt.cpu.mem.read_u32(p + 20)? as usize
                    }
                    _ => return Ok(0),
                };
                rt.mp_invoke(face, 8, &[next as u32, next as u32])?;
                Ok(1)
            })();
            let release = rt.mp_invoke(face, 1, &[]);
            let answer = answer?;
            release?;
            Ok(answer)
        })
    }

    fn mp_compose_text_widget(&mut self, owner: u32, p: u32) -> Result<u32, Error> {
        let w = &self.mp.widgets[&owner];
        let (layout, model, extent, props) =
            (w.text_layout, w.model, w.extent, w.properties.clone());
        let inset = props[&0x100]
            .saturating_add(props[&0x120])
            .saturating_mul(2)
            .min(i32::MAX as u32) as i32;
        self.cpu
            .mem
            .write_u32(p, extent[0].saturating_sub(inset).max(0) as u32)?;
        self.cpu
            .mem
            .write_u32(p + 4, extent[1].saturating_sub(inset).max(0) as u32)?;
        for prop in [0x152u16, 0x140, 0x130, 0x150] {
            self.mp_invoke(layout, 3, &[0x801, prop as u32, props[&prop]])?;
        }
        let f = props[&0x153];
        self.mp_layout_mask(
            layout,
            if f & 4 != 0 {
                Some(props[&0x227] as u16)
            } else {
                None
            },
        );
        let flags = if f & 1 != 0 {
            0x10000000 | if f & 8 == 0 { 0x20000000 } else { 0 }
        } else if f & 16 != 0 && !self.mp.widgets[&owner].focus {
            0x40000000
        } else {
            0
        };
        self.mp_invoke(layout, 5, &[model, p, flags])?;
        Ok(layout)
    }

    fn mp_draw_widget_bitmap(
        &mut self,
        owner: u32,
        source: u32,
        dst: u32,
        clip: Rect,
        x: i32,
        y: i32,
    ) -> Result<(), Error> {
        self.display.sync_bitmap(&self.cpu.mem, source)?;
        let bitmap = self
            .display
            .bitmap(source)
            .ok_or(HleError::NotAnObject { addr: source })?;
        let [w, h] = self.mp.widgets[&owner]
            .scale
            .unwrap_or([bitmap.width as i32, bitmap.height as i32]);
        let (Ok(left), Ok(top), Ok(width), Ok(height)) = (
            i16::try_from(x),
            i16::try_from(y),
            i16::try_from(w),
            i16::try_from(h),
        ) else {
            return Ok(());
        };
        let Some(area) = Rect::new(left, top, width, height).clipped(clip) else {
            return Ok(());
        };
        if w <= 0 || h <= 0 || bitmap.width == 0 || bitmap.height == 0 {
            return Ok(());
        }
        if w == bitmap.width as i32 && h == bitmap.height as i32 {
            self.display.blt_in(
                &mut self.cpu.mem,
                dst,
                area.x as i32,
                area.y as i32,
                area.dx as i32,
                area.dy as i32,
                source,
                area.x as i32 - x,
                area.y as i32 - y,
                self.display.default_rop(source),
            )?;
            return Ok(());
        }
        let count = area.dx as usize * area.dy as usize;
        if count > 4 << 20 {
            return Err(HleError::Unsupported {
                what: "widget scale exceeds pixel budget".into(),
            }
            .into());
        }
        let alpha = self.display.picture_alpha(source, bitmap.width as usize);
        let mut image = resource::Bitmap {
            width: area.dx as usize,
            height: area.dy as usize,
            pixels: Vec::with_capacity(count * 3),
            palette: None,
            alpha: resource::Alpha::Opaque,
        };
        let mut coverage = Vec::with_capacity(count);
        self.mp_temp(4, |rt, p| {
            for row in 0..area.dy as i32 {
                for col in 0..area.dx as i32 {
                    let sx =
                        ((area.x as i32 - x + col) as i64 * bitmap.width as i64 / w as i64) as u32;
                    let sy =
                        ((area.y as i32 - y + row) as i64 * bitmap.height as i64 / h as i64) as u32;
                    rt.display.get_pixel(&mut rt.cpu.mem, source, sx, sy, p)?;
                    let native = rt.cpu.mem.read_u32(p)?;
                    let rgb = rt.display.pixel_rgb(&rt.cpu.mem, source, native)?;
                    let (r, g, b) = crate::device::split_rgb(rgb);
                    image.pixels.extend_from_slice(&[r, g, b]);
                    coverage.push(
                        alpha
                            .as_ref()
                            .map(|a| a.at(sx as usize, sy as usize))
                            .unwrap_or(255),
                    );
                }
            }
            Ok(())
        })?;
        image.alpha = resource::Alpha::Pixel(coverage);
        let scaled = self.raster(&image)?;
        let answer = self.display.blt_in(
            &mut self.cpu.mem,
            dst,
            area.x as i32,
            area.y as i32,
            area.dx as i32,
            area.dy as i32,
            scaled,
            0,
            0,
            self.display.default_rop(scaled),
        );
        let cleanup = self
            .display
            .forget(&mut self.cpu.mem, &mut self.hle, scaled);
        answer?;
        cleanup?;
        Ok(())
    }

    pub(super) fn mp_widget(&mut self, owner: u32, slot: u32) -> Result<u32, Error> {
        match slot {
            3 => {
                let [event, wp, dp] = self.args()?;
                let h = self.mp.widgets[&owner].handler;
                if h.function == 0 {
                    Ok(0)
                } else {
                    self.call_guest(
                        h.function,
                        &[h.context, event as u16 as u32, wp as u16 as u32, dp],
                    )
                }
            }
            4 => {
                let [desc] = self.args()?;
                if desc == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let next = Handler {
                    function: self.cpu.mem.read_u32(desc)?,
                    context: self.cpu.mem.read_u32(desc + 4)?,
                    free: self.cpu.mem.read_u32(desc + 8)?,
                };
                let old =
                    std::mem::replace(&mut self.mp.widgets.get_mut(&owner).unwrap().handler, next);
                for (offset, value) in [(0, old.function), (4, old.context), (8, old.free)] {
                    self.cpu.mem.write_u32(desc + offset, value)?;
                }
                Ok(0)
            }
            5 | 6 => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let extent = if slot == 5 {
                    self.mp_preferred(owner)?
                } else {
                    self.mp.widgets[&owner].extent
                };
                self.cpu.mem.write_u32(out, extent[0] as u32)?;
                self.cpu.mem.write_u32(out + 4, extent[1] as u32)?;
                Ok(0)
            }
            7 => {
                let [ptr] = self.args()?;
                if ptr == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let extent = [
                    self.cpu.mem.read_u32(ptr)? as i32,
                    self.cpu.mem.read_u32(ptr + 4)? as i32,
                ];
                if extent.iter().any(|v| *v < 0) {
                    return Ok(g::AEE_EBADPARM);
                }
                self.mp.widgets.get_mut(&owner).unwrap().extent = extent;
                self.mp_grid_layout(owner)?;
                self.mp_invalidate(owner)?;
                Ok(0)
            }
            8 => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let parent = self.mp.widgets[&owner].parent;
                self.cpu.mem.write_u32(out, parent)?;
                if parent != 0 {
                    self.mp_invoke(parent, 0, &[])?;
                }
                Ok(0)
            }
            9 => {
                let [parent] = self.args()?;
                let mut ancestor = parent;
                let mut seen = std::collections::HashSet::new();
                while ancestor != 0 {
                    let root = self.mp.owners.get(&ancestor).copied().unwrap_or(ancestor);
                    if root == owner || !seen.insert(root) {
                        return Ok(g::AEE_EBADPARM);
                    }
                    let Some(w) = self.mp.widgets.get(&root) else {
                        break;
                    };
                    ancestor = w.parent;
                }
                self.mp.widgets.get_mut(&owner).unwrap().parent = parent;
                Ok(0)
            }
            10 => {
                let [canvas, x, y] = self.args()?;
                self.mp_widget_draw(owner, canvas, x as i32, y as i32)?;
                Ok(0)
            }
            11 => {
                let [out, input] = self.args()?;
                if out == 0 || input == 0 {
                    return Ok(0);
                }
                if self.mp.widgets[&owner].properties[&0x150] != 0
                    || self.mp.widgets[&owner].properties[&0x157] != 0
                {
                    return Ok(0);
                }
                let [w, h] = self.mp.widgets[&owner].extent;
                let clipped = Rect::read(&self.cpu.mem, input)?.clipped(Rect::new(
                    0,
                    0,
                    w.min(i16::MAX as i32) as i16,
                    h.min(i16::MAX as i32) as i16,
                ));
                if let Some(rect) = clipped {
                    rect.write(&mut self.cpu.mem, out)?;
                    Ok(1)
                } else {
                    Ok(0)
                }
            }
            12 => {
                let [iid, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                let model = self.mp.widgets[&owner].model;
                if model == 0 {
                    Ok(g::AEE_ECLASSNOTSUPPORT)
                } else {
                    self.mp_invoke(model, 2, &[iid, out])
                }
            }
            13 => {
                let [model] = self.args()?;
                self.mp_widget_model(owner, model)
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn mp_widget_model(&mut self, owner: u32, model: u32) -> Result<u32, Error> {
        let w = &self.mp.widgets[&owner];
        let (old, node) = (w.model, w.listener);
        if model == old {
            return Ok(0);
        }
        if model != 0 {
            let class = self.mp.instances[&owner].class;
            let iid = match class {
                0x010551e6 => AEEIID_ITEXTMODEL,
                0x01054a86 => AEEIID_IINTERFACEMODEL,
                _ => AEEIID_IVALUEMODEL,
            };
            let err = self.mp_temp(4, |rt, out| {
                let result = rt.mp_invoke(model, 2, &[iid, out])?;
                if result == 0 {
                    let face = rt.cpu.mem.read_u32(out)?;
                    rt.mp_invoke(face, 1, &[])?;
                }
                Ok(result)
            })?;
            if err != 0 {
                return Ok(err);
            }
            self.mp_invoke(model, 0, &[])?;
        }
        let cancel = self.cpu.mem.read_u32(node + model_listener::CANCEL)?;
        if cancel != 0 {
            self.call_guest(cancel, &[node])?;
        }
        self.mp.widgets.get_mut(&owner).unwrap().model = model;
        if model != 0 {
            self.mp_invoke(model, 3, &[node])?;
        }
        if old != 0 {
            self.mp_invoke(old, 1, &[])?;
        }
        self.mp_invalidate(owner)?;
        Ok(0)
    }

    fn mp_widget_text(&mut self, owner: u32) -> Result<Option<Vec<u16>>, Error> {
        let model = self.mp.widgets[&owner].model;
        if model == 0 {
            return Ok(None);
        }
        let class = self.mp.instances[&owner].class;
        if class == 0x01054a86 {
            return Ok(None);
        }
        if class == 0x010551e6 {
            return self.mp_layout_text(model).map(|(text, _)| Some(text));
        }
        self.mp_temp(8, |rt, p| {
            let result = rt.mp_invoke(model, 2, &[AEEIID_IVALUEMODEL, p])?;
            if result != 0 {
                return Err(HleError::NotAnObject { addr: model }.into());
            }
            let face = rt.cpu.mem.read_u32(p)?;
            let answer = (|| -> Result<_, Error> {
                let value = rt.mp_invoke(face, 6, &[p + 4])?;
                let size = rt.cpu.mem.read_u32(p + 4)? as i32;
                if value == 0 {
                    return Ok(Some(Vec::new()));
                }
                if size > 1 << 20 {
                    return Err(HleError::Unsupported {
                        what: "widget text exceeds size budget".into(),
                    }
                    .into());
                }
                let units = rt
                    .cpu
                    .mem
                    .read_u16str(value, if size <= 0 { 32768 } else { size as usize / 2 })?;
                Ok(Some(units))
            })();
            let release = rt.mp_invoke(face, 1, &[]);
            let answer = answer?;
            release?;
            Ok(answer)
        })
    }

    fn mp_widget_bitmap_model(&mut self, owner: u32) -> Result<u32, Error> {
        if self.mp.instances[&owner].class != 0x01054a86 {
            return Ok(0);
        }
        let model = self.mp.widgets[&owner].model;
        if model == 0 {
            return Ok(0);
        }
        self.mp_temp(8, |rt, p| {
            let result = rt.mp_invoke(model, 2, &[AEEIID_IINTERFACEMODEL, p])?;
            if result != 0 {
                return Err(HleError::NotAnObject { addr: model }.into());
            }
            let face = rt.cpu.mem.read_u32(p)?;
            let answer = rt.mp_invoke(face, 6, &[g::AEEIID_IBitmap, p + 4]);
            let release = rt.mp_invoke(face, 1, &[]);
            let result = answer?;
            release?;
            if result != 0 {
                return Ok(0);
            }
            Ok(rt.cpu.mem.read_u32(p + 4)?)
        })
    }

    pub(super) fn mp_preferred(&mut self, owner: u32) -> Result<[i32; 2], Error> {
        let w = &self.mp.widgets[&owner];
        let (padding, border) = (w.properties[&0x120], w.properties[&0x100]);
        let extra = (padding.saturating_add(border))
            .saturating_mul(2)
            .min(i16::MAX as u32) as i32;
        if let Some(text) = self.mp_widget_text(owner)? {
            let font = self.mp.widgets[&owner].properties[&0x152];
            let width = self.mp_layout_measure(font, &text)?;
            let height = if font == 0 {
                self.display
                    .face(g::AEE_FONT_NORMAL)
                    .map(|f| f.height() as i32)
                    .unwrap_or(0)
            } else {
                self.mp_temp(4, |rt, p| {
                    let err = rt.mp_invoke(font, 5, &[p, 4])?;
                    if err != 0 {
                        return Err(HleError::NotAnObject { addr: font }.into());
                    }
                    Ok((rt.cpu.mem.read_u16(p)? + rt.cpu.mem.read_u16(p + 2)?) as i32)
                })?
            };
            return Ok([width.saturating_add(extra), height.saturating_add(extra)]);
        }
        let bitmap = self.mp_widget_bitmap_model(owner)?;
        if bitmap != 0 {
            let size = self
                .display
                .bitmap(bitmap)
                .map(|b| [b.width as i32 + extra, b.height as i32 + extra]);
            self.mp_invoke(bitmap, 1, &[])?;
            if let Some(size) = size {
                return Ok(size);
            }
        }
        let children = self.mp.widgets[&owner].children.clone();
        let mut size = [extra, extra];
        for child in children {
            if child.visible {
                let extent = self.mp_temp(8, |rt, out| {
                    rt.mp_invoke(child.object, 5, &[out])?;
                    Ok([
                        rt.cpu.mem.read_u32(out)? as i32,
                        rt.cpu.mem.read_u32(out + 4)? as i32,
                    ])
                })?;
                size[0] = size[0].max(child.x.saturating_add(extent[0]));
                size[1] = size[1].max(child.y.saturating_add(extent[1]));
            }
        }
        Ok(size)
    }

    pub(super) fn mp_invalidate(&mut self, owner: u32) -> Result<(), Error> {
        let Some(w) = self.mp.widgets.get(&owner) else {
            return Ok(());
        };
        if w.family == m::ROOT && w.canvas != 0 {
            let pfn = self.host_fn(HostFn::MpRedraw)?;
            if !self.timers.iter().any(|t| t.pfn == pfn && t.user == owner) {
                self.timers.push(Timer {
                    due: self.clock_ms,
                    pfn,
                    user: owner,
                    owner: self.applet,
                });
            }
        } else if w.parent != 0 {
            let parent = w.parent;
            let widget = self.mp_view(owner, m::WIDGET)?;
            self.mp_invoke(parent, 3, &[widget, 0, 0])?;
        }
        Ok(())
    }

    pub(in crate::runtime) fn mp_redraw(&mut self) -> Result<u32, Error> {
        let owner = self.cpu.r[0];
        let Some(w) = self.mp.widgets.get(&owner) else {
            return Ok(0);
        };
        let (canvas, bounds) = (w.canvas, w.bounds);
        if canvas == 0 {
            return Ok(0);
        }
        self.mp_widget_draw(owner, canvas, bounds.x as i32, bounds.y as i32)?;
        Ok(0)
    }

    pub(super) fn mp_container(
        &mut self,
        owner: u32,
        index: usize,
        slot: u32,
    ) -> Result<u32, Error> {
        if self.mp.widgets[&owner].family == m::WIDGET {
            return Ok(g::AEE_EBADPARM);
        }
        match slot {
            3 => {
                let [_widget, _rect, flags] = self.args()?;
                if flags & 8 != 0 && self.mp.widgets[&owner].family == m::ROOT {
                    let widget = &self.mp.widgets[&owner];
                    let (canvas, bounds) = (widget.canvas, widget.bounds);
                    if canvas != 0 {
                        self.mp_widget_draw(owner, canvas, bounds.x as i32, bounds.y as i32)?;
                    }
                } else {
                    self.mp_invalidate(owner)?;
                }
                Ok(0)
            }
            4 => {
                let [widget, out, rect] = self.args()?;
                self.mp_locate(owner, widget, out, rect)
            }
            5 => {
                let [widget, before, desc] = self.args()?;
                self.mp_insert(owner, widget, before, desc, false)
            }
            6 => {
                let [widget] = self.args()?;
                let Some(i) = self.mp_child_index(owner, widget) else {
                    return Ok(g::AEE_EBADPARM);
                };
                let child = self.mp.widgets.get_mut(&owner).unwrap().children.remove(i);
                if self.mp.widgets[&owner].focused == child.object {
                    self.mp.widgets.get_mut(&owner).unwrap().focused = 0;
                    self.mp_invoke(child.object, 3, &[0x700, 0, 0])?;
                }
                self.mp_invoke(child.object, 9, &[0])?;
                self.mp_invoke(child.object, 1, &[])?;
                self.mp_grid_layout(owner)?;
                self.mp_invalidate(owner)?;
                Ok(0)
            }
            7 => {
                let [reference, next, wrap] = self.args()?;
                self.mp_get_widget(owner, reference, next != 0, wrap != 0)
            }
            8 if index == m::XY || index == m::ROOT => {
                let [widget, before, desc] = self.args()?;
                self.mp_insert(owner, widget, before, desc, true)
            }
            9 if index == m::XY || index == m::ROOT => {
                let [widget, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let Some(i) = self.mp_child_index(owner, widget) else {
                    return Ok(g::AEE_EBADPARM);
                };
                let c = self.mp.widgets[&owner].children[i];
                self.cpu.mem.write_u32(out, c.x as u32)?;
                self.cpu.mem.write_u32(out + 4, c.y as u32)?;
                self.cpu.mem.write_u32(out + 8, c.visible as u32)?;
                Ok(0)
            }
            8 | 9 if index == m::GRID => self.mp_grid_descriptors(owner, slot == 9),
            10 if index == m::GRID => {
                let [widget, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let Some(i) = self.mp_child_index(owner, widget) else {
                    return Ok(g::AEE_EBADPARM);
                };
                self.cpu
                    .mem
                    .write_u8(out, self.mp.widgets[&owner].children[i].visible as u8)?;
                Ok(0)
            }
            11 if index == m::GRID => {
                let [widget, before, desc] = self.args()?;
                self.mp_insert(owner, widget, before, desc, true)
            }
            10 if index == m::ROOT => {
                let [canvas, rect] = self.args()?;
                if rect == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let bounds = Rect::read(&self.cpu.mem, rect)?;
                if canvas != 0 {
                    self.mp_invoke(canvas, 0, &[])?;
                }
                let w = self.mp.widgets.get_mut(&owner).unwrap();
                let old = std::mem::replace(&mut w.canvas, canvas);
                w.bounds = bounds;
                w.extent = [bounds.dx.max(0) as i32, bounds.dy.max(0) as i32];
                if old != 0 {
                    self.mp_invoke(old, 1, &[])?;
                }
                self.mp_invalidate(owner)?;
                Ok(0)
            }
            11 if index == m::ROOT => {
                let [out, rect] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let w = &self.mp.widgets[&owner];
                let (canvas, bounds) = (w.canvas, w.bounds);
                self.cpu.mem.write_u32(out, canvas)?;
                if rect != 0 {
                    bounds.write(&mut self.cpu.mem, rect)?;
                }
                if canvas == 0 {
                    Ok(g::AEE_EFAILED)
                } else {
                    self.mp_invoke(canvas, 0, &[])?;
                    Ok(0)
                }
            }
            _ => Err(Error::Hle(HleError::Unimplemented {
                id: abi::method_id(index, slot),
                label: abi::label(abi::method_id(index, slot)).into(),
                this: owner,
            })),
        }
    }

    pub(super) fn mp_child_index(&self, owner: u32, widget: u32) -> Option<usize> {
        let children = &self.mp.widgets.get(&owner)?.children;
        match widget {
            0 | 1 => children.len().checked_sub(1),
            u32::MAX => (!children.is_empty()).then_some(0),
            _ => children.iter().position(|c| c.object == widget),
        }
    }

    pub(super) fn mp_insert(
        &mut self,
        owner: u32,
        widget: u32,
        before: u32,
        desc: u32,
        update: bool,
    ) -> Result<u32, Error> {
        let family = self.mp.widgets[&owner].family;
        let current = self.mp_child_index(owner, widget);
        if update && current.is_none() {
            return Ok(g::AEE_EBADPARM);
        }
        if !update {
            if widget <= 1
                || widget == u32::MAX
                || self
                    .hle
                    .object(widget)
                    .is_some_and(|o| o.iface != "IWidget")
            {
                return Ok(g::AEE_EBADPARM);
            }
            let mut ancestor = owner;
            let mut visited = std::collections::HashSet::new();
            while visited.insert(ancestor) {
                if self.mp.owners.get(&widget).copied() == Some(ancestor) {
                    return Ok(g::AEE_EBADPARM);
                }
                let Some(w) = self.mp.widgets.get(&ancestor) else {
                    break;
                };
                if w.parent == 0 {
                    break;
                }
                ancestor = self.mp.owners.get(&w.parent).copied().unwrap_or(w.parent);
            }
            let parent = self.mp_temp(4, |rt, out| {
                rt.mp_invoke(widget, 8, &[out])?;
                Ok(rt.cpu.mem.read_u32(out)?)
            })?;
            if parent != 0 {
                self.mp_invoke(parent, 1, &[])?;
                return Ok(g::AEE_EBADPARM);
            }
        }
        if before > 1 && before != u32::MAX && self.mp_child_index(owner, before).is_none() {
            return Ok(g::AEE_EBADPARM);
        }
        let mut child = if update {
            self.mp.widgets[&owner].children[current.unwrap()]
        } else {
            Child {
                object: widget,
                x: 0,
                y: 0,
                visible: true,
            }
        };
        if desc != 0 {
            if family == m::GRID {
                child.visible = self.cpu.mem.read_u8(desc)? != 0;
            } else {
                child.x = self.cpu.mem.read_u32(desc)? as i32;
                child.y = self.cpu.mem.read_u32(desc + 4)? as i32;
                child.visible = self.cpu.mem.read_u8(desc + 8)? != 0;
            }
        }
        if !update {
            self.mp_invoke(widget, 0, &[])?;
            let parent = self.mp_view(owner, family)?;
            self.mp_invoke(widget, 9, &[parent])?;
        }
        let children = &mut self.mp.widgets.get_mut(&owner).unwrap().children;
        let old = if update {
            children.remove(current.unwrap());
            current.unwrap()
        } else {
            children.len()
        };
        let position = match before {
            0 if update => old.min(children.len()),
            0 | 1 => children.len(),
            u32::MAX => 0,
            _ => children
                .iter()
                .position(|c| c.object == before)
                .unwrap_or(old.min(children.len())),
        };
        children.insert(position, child);
        self.mp_grid_layout(owner)?;
        self.mp_invalidate(owner)?;
        Ok(0)
    }

    pub(super) fn mp_get_widget(
        &mut self,
        owner: u32,
        reference: u32,
        next: bool,
        wrap: bool,
    ) -> Result<u32, Error> {
        let children = &self.mp.widgets[&owner].children;
        let n = children.len();
        if n == 0 {
            return Ok(0);
        }
        let i = if reference == 0 {
            Some(if next { 0 } else { n - 1 })
        } else if let Some(i) = self.mp_child_index(owner, reference) {
            if next {
                if i + 1 < n {
                    Some(i + 1)
                } else if wrap {
                    Some(0)
                } else {
                    None
                }
            } else if i > 0 {
                Some(i - 1)
            } else if wrap {
                Some(n - 1)
            } else {
                None
            }
        } else {
            None
        };
        let object = i.map(|i| children[i].object).unwrap_or(0);
        if object != 0 {
            self.mp_invoke(object, 0, &[])?;
        }
        Ok(object)
    }

    pub(super) fn mp_locate(
        &mut self,
        owner: u32,
        widget: u32,
        out: u32,
        rect: u32,
    ) -> Result<u32, Error> {
        if rect == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        let Some(i) = self.mp_child_index(owner, widget) else {
            return Ok(g::AEE_EBADPARM);
        };
        let child = self.mp.widgets[&owner].children[i];
        let mut rc = Rect::read(&self.cpu.mem, rect)?;
        let bounds = self.mp.widgets[&owner].bounds;
        let x = rc.x as i64
            + child.x as i64
            + if self.mp.widgets[&owner].family == m::ROOT {
                bounds.x as i64
            } else {
                0
            };
        let y = rc.y as i64
            + child.y as i64
            + if self.mp.widgets[&owner].family == m::ROOT {
                bounds.y as i64
            } else {
                0
            };
        let (Ok(x), Ok(y)) = (i16::try_from(x), i16::try_from(y)) else {
            return Ok(g::AEE_EBADPARM);
        };
        rc.x = x;
        rc.y = y;
        rc.write(&mut self.cpu.mem, rect)?;
        let parent = self.mp.widgets[&owner].parent;
        if parent != 0 {
            let face = self.mp_view(owner, m::WIDGET)?;
            self.mp_invoke(parent, 4, &[face, out, rect])
        } else {
            if out != 0 {
                let face = self.mp_view(owner, self.mp.widgets[&owner].family)?;
                self.cpu.mem.write_u32(out, face)?;
                self.mp_invoke(face, 0, &[])?;
            }
            Ok(0)
        }
    }

    pub(super) fn mp_grid_descriptors(&mut self, owner: u32, set: bool) -> Result<u32, Error> {
        let [rows, nrows, cols, ncols] = self.args()?;
        if set {
            let mut replacements = Vec::new();
            for (ptr, countptr) in [(rows, nrows), (cols, ncols)] {
                if ptr == 0 {
                    replacements.push(None);
                    continue;
                }
                if countptr == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let count = self.cpu.mem.read_u16(countptr)? as usize;
                let mut cells = Vec::with_capacity(count);
                for i in 0..count {
                    let p = ptr
                        .checked_add(i as u32 * 8)
                        .ok_or(HleError::NotAnObject { addr: ptr })?;
                    let cell = Cell {
                        kind: self.cpu.mem.read_u16(p)? as u16,
                        value: self.cpu.mem.read_u16(p + 2)? as u16,
                        before: self.cpu.mem.read_u16(p + 4)? as u16,
                        after: self.cpu.mem.read_u16(p + 6)? as u16,
                    };
                    if ![1, 2, 4, 8].contains(&cell.kind) {
                        return Ok(g::AEE_EBADPARM);
                    }
                    cells.push(cell);
                }
                replacements.push(Some(cells));
            }
            let w = self.mp.widgets.get_mut(&owner).unwrap();
            let changed = replacements[0].as_ref().is_some_and(|r| *r != w.rows)
                || replacements[1].as_ref().is_some_and(|c| *c != w.cols);
            if !changed {
                return Ok(g::AEE_EFAILED);
            }
            if let Some(cols) = replacements.pop().unwrap() {
                w.cols = cols;
            }
            if let Some(rows) = replacements.pop().unwrap() {
                w.rows = rows;
            }
            self.mp_grid_layout(owner)?;
            self.mp_invalidate(owner)?;
        } else {
            let w = &self.mp.widgets[&owner];
            for (ptr, countptr, cells) in [(rows, nrows, &w.rows), (cols, ncols, &w.cols)] {
                if countptr == 0 {
                    continue;
                }
                let capacity = self.cpu.mem.read_u16(countptr)? as usize;
                if ptr != 0 {
                    for (i, cell) in cells.iter().take(capacity).enumerate() {
                        for (j, value) in [cell.kind, cell.value, cell.before, cell.after]
                            .iter()
                            .enumerate()
                        {
                            self.cpu
                                .mem
                                .write_u16(ptr + i as u32 * 8 + j as u32 * 2, *value as u32)?;
                        }
                    }
                }
                self.cpu.mem.write_u16(countptr, cells.len() as u32)?;
            }
        }
        Ok(0)
    }

    pub(super) fn mp_grid_layout(&mut self, owner: u32) -> Result<(), Error> {
        let Some(w) = self.mp.widgets.get(&owner) else {
            return Ok(());
        };
        if w.family != m::GRID || !w.layout || w.rows.is_empty() || w.cols.is_empty() {
            return Ok(());
        }
        let (rows, cols, extent, children) =
            (w.rows.clone(), w.cols.clone(), w.extent, w.children.clone());
        let mut sizes = Vec::with_capacity(children.len());
        let mut preferred = Vec::with_capacity(children.len());
        for child in &children {
            let (size, pref) = self.mp_temp(16, |rt, p| {
                rt.mp_invoke(child.object, 6, &[p])?;
                rt.mp_invoke(child.object, 5, &[p + 8])?;
                Ok((
                    [
                        rt.cpu.mem.read_u32(p)? as i32,
                        rt.cpu.mem.read_u32(p + 4)? as i32,
                    ],
                    [
                        rt.cpu.mem.read_u32(p + 8)? as i32,
                        rt.cpu.mem.read_u32(p + 12)? as i32,
                    ],
                ))
            })?;
            sizes.push(size);
            preferred.push(pref);
        }
        let axis = |cells: &[Cell], direction: usize| -> Vec<i32> {
            let mut result = vec![0; cells.len()];
            let mut used = 0i64;
            let mut weight = 0i64;
            for (j, c) in cells.iter().enumerate() {
                let mut content = 0;
                if c.kind == 1 {
                    content = c.value as i32;
                } else if c.kind == 8 {
                    weight += c.value as i64;
                } else {
                    for i in 0..children.len() {
                        let k = if direction == 0 {
                            i % cols.len()
                        } else {
                            i / cols.len()
                        };
                        if k == j && children[i].visible {
                            content = content.max(if c.kind == 2 {
                                sizes[i][direction]
                            } else {
                                preferred[i][direction]
                            });
                        }
                    }
                }
                result[j] = content
                    .max(0)
                    .saturating_add(c.before as i32)
                    .saturating_add(c.after as i32);
                used += result[j] as i64;
            }
            let available = (extent[direction] as i64 - used).max(0);
            let mut accumulated = 0i64;
            let mut distributed = 0i64;
            if weight > 0 {
                for (j, c) in cells.iter().enumerate() {
                    if c.kind == 8 {
                        accumulated += c.value as i64;
                        let end = available * accumulated / weight;
                        result[j] += (end - distributed) as i32;
                        distributed = end;
                    }
                }
            }
            result
        };
        let widths = axis(&cols, 0);
        let heights = axis(&rows, 1);
        for (i, child) in children.iter().enumerate() {
            let col = i % cols.len();
            let row = i / cols.len();
            if row >= rows.len() {
                break;
            }
            let x = widths[..col]
                .iter()
                .fold(0i32, |a, b| a.saturating_add(*b))
                .saturating_add(cols[col].before as i32);
            let y = heights[..row]
                .iter()
                .fold(0i32, |a, b| a.saturating_add(*b))
                .saturating_add(rows[row].before as i32);
            let size = [
                (widths[col] - cols[col].before as i32 - cols[col].after as i32).max(0),
                (heights[row] - rows[row].before as i32 - rows[row].after as i32).max(0),
            ];
            if let Some(c) = self
                .mp
                .widgets
                .get_mut(&owner)
                .and_then(|w| w.children.iter_mut().find(|c| c.object == child.object))
            {
                c.x = x;
                c.y = y;
            }
            self.mp_temp(8, |rt, p| {
                rt.cpu.mem.write_u32(p, size[0] as u32)?;
                rt.cpu.mem.write_u32(p + 4, size[1] as u32)?;
                rt.mp_invoke(child.object, 7, &[p])?;
                Ok(())
            })?;
        }
        Ok(())
    }

    pub(super) fn mp_widget_draw(
        &mut self,
        owner: u32,
        canvas: u32,
        x: i32,
        y: i32,
    ) -> Result<(), Error> {
        let Some(w) = self.mp.widgets.get(&owner) else {
            return Ok(());
        };
        let transparency = w.properties[&0x157];
        if transparency == 255 || canvas == 0 {
            return Ok(());
        }
        if transparency == 0 {
            return self.mp_widget_paint(owner, canvas, x, y);
        }
        let extent = w.extent;
        self.mp_temp(16, |rt, p| {
            let result = rt.mp_invoke(canvas, 3, &[p])?;
            if result != 0 {
                return Ok(());
            }
            let dst = rt.cpu.mem.read_u32(p)?;
            rt.mp_invoke(canvas, 5, &[p + 4])?;
            let old = Rect::read(&rt.cpu.mem, p + 4)?;
            let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
                i16::try_from(x),
                i16::try_from(y),
                i16::try_from(extent[0]),
                i16::try_from(extent[1]),
            ) else {
                return Ok(());
            };
            let Some(clip) = Rect::new(x, y, w, h).clipped(old) else {
                return Ok(());
            };
            let Some(bitmap) = rt.display.bitmap(dst) else {
                return Err(HleError::NotAnObject { addr: dst }.into());
            };
            let scratch = rt.display.new_bitmap(
                &mut rt.cpu.mem,
                &mut rt.hle,
                clip.dx as u16,
                clip.dy as u16,
                bitmap.depth,
            )?;
            let result = (|| -> Result<(), Error> {
                rt.display.blt_in(
                    &mut rt.cpu.mem,
                    scratch,
                    0,
                    0,
                    clip.dx as i32,
                    clip.dy as i32,
                    dst,
                    clip.x as i32,
                    clip.y as i32,
                    g::AEE_RO_COPY,
                )?;
                rt.create_displaycanvas(p + 12)?;
                let local = rt.cpu.mem.read_u32(p + 12)?;
                rt.cpu.mem.write_u32(local + canvas::BITMAP_OFF, scratch)?;
                rt.write_canvas_clip(local, canvas::Clip::whole(clip.dx as u32, clip.dy as u32))?;
                let draw = rt.mp_widget_paint(
                    owner,
                    local,
                    x as i32 - clip.x as i32,
                    y as i32 - clip.y as i32,
                );
                rt.hle.forget(local);
                draw?;
                let alpha = crate::display::AlphaMap::new(
                    vec![(255 - transparency) as u8; clip.dx as usize * clip.dy as usize],
                    clip.dx as usize,
                );
                rt.display.set_alpha(scratch, alpha)?;
                rt.display.blt_in(
                    &mut rt.cpu.mem,
                    dst,
                    clip.x as i32,
                    clip.y as i32,
                    clip.dx as i32,
                    clip.dy as i32,
                    scratch,
                    0,
                    0,
                    g::AEE_RO_BLEND,
                )?;
                Ok(())
            })();
            let cleanup = rt.display.forget(&mut rt.cpu.mem, &mut rt.hle, scratch);
            result?;
            cleanup?;
            Ok(())
        })
    }

    fn mp_widget_paint(&mut self, owner: u32, canvas: u32, x: i32, y: i32) -> Result<(), Error> {
        if canvas == 0 {
            return Ok(());
        }
        let w = &self.mp.widgets[&owner];
        let (extent, properties, children) = (w.extent, w.properties.clone(), w.children.clone());
        self.mp_temp(32, |rt, p| {
            if rt.mp_invoke(canvas, 5, &[p])? != 0 {
                return Ok(());
            }
            let old = Rect::read(&rt.cpu.mem, p)?;
            let (Ok(x16), Ok(y16)) = (i16::try_from(x), i16::try_from(y)) else {
                return Ok(());
            };
            let bounds = Rect::new(
                x16,
                y16,
                extent[0].clamp(0, i16::MAX as i32) as i16,
                extent[1].clamp(0, i16::MAX as i32) as i16,
            );
            let Some(clip) = bounds.clipped(old) else {
                return Ok(());
            };
            clip.write(&mut rt.cpu.mem, p + 8)?;
            rt.mp_invoke(canvas, 6, &[p + 8])?;
            let result = (|| -> Result<(), Error> {
                if rt.mp_invoke(canvas, 3, &[p + 16])? != 0 {
                    return Ok(());
                }
                let bitmap = rt.cpu.mem.read_u32(p + 16)?;
                if bitmap != 0 && properties[&0x150] == 0 {
                    rt.display.fill_rect(
                        &mut rt.cpu.mem,
                        bitmap,
                        p + 8,
                        rgb_to_native(properties[&0x130]),
                        g::AEE_RO_COPY,
                    )?;
                }
                let border = properties[&0x100].min(i16::MAX as u32) as i16;
                if border > 0 {
                    for area in [
                        Rect::new(x16, y16, bounds.dx, border.min(bounds.dy)),
                        Rect::new(
                            x16,
                            (y16 as i32 + bounds.dy as i32 - border as i32)
                                .clamp(i16::MIN as i32, i16::MAX as i32)
                                as i16,
                            bounds.dx,
                            border.min(bounds.dy),
                        ),
                        Rect::new(x16, y16, border.min(bounds.dx), bounds.dy),
                        Rect::new(
                            (x16 as i32 + bounds.dx as i32 - border as i32)
                                .clamp(i16::MIN as i32, i16::MAX as i32)
                                as i16,
                            y16,
                            border.min(bounds.dx),
                            bounds.dy,
                        ),
                    ] {
                        if let Some(area) = area.clipped(clip) {
                            area.write(&mut rt.cpu.mem, p + 24)?;
                            rt.display.fill_rect(
                                &mut rt.cpu.mem,
                                bitmap,
                                p + 24,
                                rgb_to_native(properties[&0x110]),
                                g::AEE_RO_COPY,
                            )?;
                        }
                    }
                }
                let inset = properties[&0x100]
                    .saturating_add(properties[&0x120])
                    .min(i16::MAX as u32) as i32;
                let text_layout = rt.mp.widgets[&owner].text_layout;
                if text_layout != 0 {
                    rt.mp_compose_text_widget(owner, p + 16)?;
                    let left = x
                        .saturating_add(inset)
                        .saturating_sub(properties[&0x154] as i32);
                    let top = y
                        .saturating_add(inset)
                        .saturating_sub(properties[&0x155] as i32);
                    rt.mp_invoke(text_layout, 6, &[canvas, left as u32, top as u32])?;
                    if rt.mp.widgets[&owner].focus {
                        let model = rt.mp.widgets[&owner].model;
                        let (_, selection) = rt.mp_layout_text(model)?;
                        if selection[0] == selection[1]
                            && rt.mp_invoke(text_layout, 10, &[selection[0] as u32, p + 16])? == 0
                        {
                            let mut caret = Rect::read(&rt.cpu.mem, p + 16)?;
                            let cx = left.saturating_add(caret.x as i32);
                            let cy = top.saturating_add(caret.y as i32);
                            if let (Ok(cx), Ok(cy)) = (i16::try_from(cx), i16::try_from(cy)) {
                                caret.x = cx;
                                caret.y = cy;
                                if let Some(caret) = caret.clipped(clip) {
                                    caret.write(&mut rt.cpu.mem, p + 24)?;
                                    rt.display.fill_rect(
                                        &mut rt.cpu.mem,
                                        bitmap,
                                        p + 24,
                                        rgb_to_native(properties[&0x140]),
                                        g::AEE_RO_COPY,
                                    )?;
                                }
                            }
                        }
                    }
                } else if let Some(text) = rt.mp_widget_text(owner)? {
                    let font = properties[&0x152];
                    let len = text.len();
                    rt.mp_temp((len as u32 + 1) * 2, |rt, ptr| {
                        for (i, c) in text.iter().enumerate() {
                            rt.cpu.mem.write_u16(ptr + i as u32 * 2, *c as u32)?;
                        }
                        let left = x
                            .saturating_add(inset)
                            .saturating_sub(properties[&0x154] as i32);
                        let top = y
                            .saturating_add(inset)
                            .saturating_sub(properties[&0x155] as i32);
                        let flags = g::IDF_TEXT_TRANSPARENT
                            | if properties[&0x151] != 0 {
                                g::IDF_TEXT_INVERTED
                            } else {
                                0
                            };
                        if font != 0 {
                            rt.mp_invoke(
                                font,
                                3,
                                &[
                                    bitmap,
                                    left as u32,
                                    top as u32,
                                    ptr,
                                    len as u32,
                                    rgb_to_native(properties[&0x140]),
                                    rgb_to_native(properties[&0x130]),
                                    p + 8,
                                    flags,
                                ],
                            )?;
                        } else if let Some(face) = rt.display.face(g::AEE_FONT_NORMAL) {
                            rt.display.draw_text_into(
                                &mut rt.cpu.mem,
                                &face,
                                bitmap,
                                ptr,
                                len as i32,
                                left,
                                top,
                                rgb_to_native(properties[&0x140]),
                                0,
                                p + 8,
                                flags,
                            )?;
                        }
                        Ok(())
                    })?;
                }
                let source = rt.mp_widget_bitmap_model(owner)?;
                if source != 0 {
                    let draw = rt.mp_draw_widget_bitmap(
                        owner,
                        source,
                        bitmap,
                        clip,
                        x.saturating_add(inset),
                        y.saturating_add(inset),
                    );
                    let release = rt.mp_invoke(source, 1, &[]);
                    draw?;
                    release?;
                }
                for child in children {
                    if child.visible {
                        rt.mp_invoke(
                            child.object,
                            10,
                            &[
                                canvas,
                                x.saturating_add(child.x)
                                    .saturating_sub(properties[&0x154] as i32)
                                    as u32,
                                y.saturating_add(child.y)
                                    .saturating_sub(properties[&0x155] as i32)
                                    as u32,
                            ],
                        )?;
                    }
                }
                Ok(())
            })();
            let restore = rt.mp_invoke(canvas, 6, &[p]);
            result?;
            restore?;
            Ok(())
        })
    }
}
