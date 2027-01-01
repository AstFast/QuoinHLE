//! Shared object identity and lifetime for the MP application framework.
use super::*;
use crate::abi::mp as m;
mod fonts;
mod layout;
mod markup;
mod resources;
mod rich;
mod transition;
mod video;
mod widget;

#[derive(Default)]
pub(super) struct State {
    owners: HashMap<u32, u32>,
    instances: HashMap<u32, Instance>,
    arrays: HashMap<u32, ArrayModel>,
    rich: HashMap<u32, Vec<markup::Tag>>,
    widgets: HashMap<u32, widget::Widget>,
    layouts: HashMap<u32, layout::Layout>,
    fonts: HashMap<u32, fonts::HFont>,
    resfiles: HashMap<u32, resources::ResFile>,
    transitions: HashMap<u32, transition::Transition>,
    videos: HashMap<u32, video::Video>,
}

struct Instance {
    class: u32,
    faces: HashMap<usize, u32>,
    listeners: Vec<u32>,
}

#[derive(Clone, Copy, Default)]
struct ArrayModel {
    items: u32,
    count: u32,
    stride: u16,
}

pub(super) fn class_interface(class: u32) -> Option<usize> {
    match class {
        0x010551c1 => Some(m::ARRAY),
        g::AEECLSID_MEDIAMPEG4 => Some(m::VIDEO),
        0x010ac7e5..=0x010ac7ea => Some(m::TWEEN),
        0x0106f266 | 0x0106f265 | 0x0106f9ec | 0x010734f1 | 0x01071964 => Some(m::TRANSITION),
        0x0105522f => Some(m::RESFILE),
        0x01035156 | 0x01079324 => Some(m::TYPEFACE),
        0x0103bd08 | 0x0103bda6 | 0x010566cc => Some(m::LAYOUT),
        0x010551e0 | 0x010551e6 | 0x01054a86 => Some(m::WIDGET),
        0x010551ed => Some(m::XY),
        0x010551cc => Some(m::GRID),
        0x01055241 => Some(m::ROOT),
        _ => None,
    }
}

impl Runtime {
    fn mp_owner(&self, object: u32) -> Result<u32, Error> {
        self.mp
            .owners
            .get(&object)
            .copied()
            .ok_or_else(|| Error::Hle(HleError::NotAnObject { addr: object }))
    }

    fn mp_new(&mut self, index: usize, class: u32) -> Result<u32, Error> {
        let info = abi::host_iface(index).ok_or(HleError::NotAnObject { addr: 0 })?;
        let vtable = self.hle.vtable(&mut self.cpu.mem, index)?;
        let object = self.hle.new_object_with_vtable(
            &mut self.cpu.mem,
            info.names[0],
            class,
            vtable,
            16,
            4,
        )?;
        self.mp.owners.insert(object, object);
        self.mp.instances.insert(
            object,
            Instance {
                class,
                faces: HashMap::from([(index, object)]),
                listeners: Vec::new(),
            },
        );
        Ok(object)
    }

    pub(super) fn mp_create(&mut self, class: u32, out: u32) -> Result<u32, Error> {
        if out == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        self.cpu.mem.write_u32(out, 0)?;
        let Some(index) = class_interface(class) else {
            return Ok(g::AEE_ECLASSNOTSUPPORT);
        };
        let object = self.mp_new(index, class)?;
        if index == m::ARRAY {
            self.mp.arrays.insert(object, ArrayModel::default());
        }
        if index == m::LAYOUT {
            self.mp.layouts.insert(object, layout::Layout::default());
        }
        if index == m::RESFILE {
            self.mp
                .resfiles
                .insert(object, resources::ResFile::default());
        }
        if index == m::TRANSITION {
            self.mp
                .transitions
                .insert(object, transition::Transition::default());
        }
        if index == m::VIDEO {
            self.mp_init_video(object, class);
        }
        if [m::WIDGET, m::XY, m::GRID, m::ROOT].contains(&index) {
            self.mp_init_widget(object, class, index)?;
        }
        self.cpu.mem.write_u32(out, object)?;
        Ok(0)
    }

    fn mp_view(&mut self, owner: u32, index: usize) -> Result<u32, Error> {
        if let Some(face) = self
            .mp
            .instances
            .get(&owner)
            .and_then(|o| o.faces.get(&index))
        {
            return Ok(*face);
        }
        let class = self
            .mp
            .instances
            .get(&owner)
            .ok_or(HleError::NotAnObject { addr: owner })?
            .class;
        let info = abi::host_iface(index).ok_or(HleError::NotAnObject { addr: owner })?;
        let vtable = self.hle.vtable(&mut self.cpu.mem, index)?;
        let face = self.hle.new_object_with_vtable(
            &mut self.cpu.mem,
            info.names[0],
            class,
            vtable,
            16,
            4,
        )?;
        self.cpu.mem.write_u32(face + 8, owner)?;
        self.mp.owners.insert(face, owner);
        self.mp
            .instances
            .get_mut(&owner)
            .unwrap()
            .faces
            .insert(index, face);
        Ok(face)
    }

    pub(in crate::runtime) fn mp_invoke(
        &mut self,
        object: u32,
        slot: u32,
        args: &[u32],
    ) -> Result<u32, Error> {
        let table = self.cpu.mem.read_u32(object)?;
        let address = slot
            .checked_mul(4)
            .and_then(|offset| table.checked_add(offset))
            .ok_or(HleError::NotAnObject { addr: object })?;
        let entry = self.cpu.mem.read_u32(address)?;
        let mut words = Vec::with_capacity(args.len() + 1);
        words.push(object);
        words.extend_from_slice(args);
        self.call_guest(entry, &words)
    }

    pub(super) fn mp_forget(&mut self, owner: u32) -> Result<(), Error> {
        if let Some(instance) = self.mp.instances.remove(&owner) {
            for node in instance.listeners {
                if self
                    .cpu
                    .mem
                    .read_u32(node + model_listener::CANCEL_DATA)
                    .ok()
                    == Some(owner)
                {
                    self.cpu.mem.write_u32(node + model_listener::CANCEL, 0)?;
                    self.cpu
                        .mem
                        .write_u32(node + model_listener::CANCEL_DATA, 0)?;
                }
            }
            for face in instance.faces.values() {
                self.mp.owners.remove(face);
                self.hle.forget(*face);
            }
        }
        self.mp.arrays.remove(&owner);
        Ok(())
    }

    fn mp_drop(&mut self, owner: u32) -> Result<(), Error> {
        self.mp_drop_video(owner)?;
        self.mp_drop_transition(owner)?;
        self.mp.resfiles.remove(&owner);
        self.mp_drop_font(owner)?;
        self.mp_drop_layout(owner)?;
        self.mp_drop_widget(owner)?;
        self.mp_drop_rich(owner);
        self.mp_forget(owner)?;
        if self.text_models.contains_key(&owner) {
            self.textmodel_drop(owner);
        }
        Ok(())
    }

    pub(super) fn mp_call(&mut self, id: u32) -> Result<u32, Error> {
        let this = self.cpu.r[0];
        let owner = self.mp_owner(this)?;
        let index = abi::iface_of_method_id(id);
        let slot = abi::slot_of_method_id(id);
        if abi::host_iface(index).is_none_or(|i| slot as usize >= i.methods.len())
            || self
                .mp
                .instances
                .get(&owner)
                .and_then(|o| o.faces.get(&index))
                .copied()
                != Some(this)
        {
            return Err(HleError::Unimplemented {
                id,
                label: abi::label(id).into(),
                this,
            }
            .into());
        }
        match slot {
            0 => {
                return self
                    .hle
                    .change_refs(&mut self.cpu.mem, owner, 1)
                    .map_err(Error::Hle)
            }
            1 => {
                let refs = self.hle.change_refs(&mut self.cpu.mem, owner, -1)?;
                if refs == 0 {
                    self.mp_drop(owner)?;
                }
                return Ok(refs);
            }
            2 => {
                let [iid, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                if self.text_models.contains_key(&owner) {
                    let face = match iid {
                        m::IID_RICH => this,
                        AEEIID_ITEXTMODEL | AEEIID_IMODEL => owner,
                        x if x == g::AEEIID_IQI => owner,
                        _ => 0,
                    };
                    self.cpu.mem.write_u32(out, face)?;
                    if face != 0 {
                        self.hle.change_refs(&mut self.cpu.mem, owner, 1)?;
                        return Ok(0);
                    }
                    return Ok(g::AEE_ECLASSNOTSUPPORT);
                }
                if self.mp.widgets.contains_key(&owner) {
                    return self.mp_widget_qi(owner, iid, out);
                }
                let accepts = iid == m::iid(index)
                    || index == m::VIDEO && iid == g::AEEIID_IMedia
                    || index == m::HFONT && iid == g::AEEIID_IFont
                    || iid == g::AEEIID_IQI
                    || index == m::ARRAY && [0x0101593a, 0x01015936].contains(&iid);
                self.cpu
                    .mem
                    .write_u32(out, if accepts { this } else { 0 })?;
                if accepts {
                    self.hle.change_refs(&mut self.cpu.mem, owner, 1)?;
                    return Ok(0);
                }
                return Ok(g::AEE_ECLASSNOTSUPPORT);
            }
            _ => {}
        }
        match index {
            m::WIDGET | m::HANDLER if self.mp.widgets.contains_key(&owner) => {
                self.mp_widget(owner, slot)
            }
            m::CONTAINER | m::XY | m::GRID | m::ROOT if self.mp.widgets.contains_key(&owner) => {
                self.mp_container(owner, index, slot)
            }
            m::LAYOUT if self.mp.layouts.contains_key(&owner) => self.mp_layout(owner, slot),
            m::TWEEN => self.mp_tween(owner, slot),
            m::VIDEO if self.mp.videos.contains_key(&owner) => self.mp_video(owner, slot),
            m::TRANSITION if self.mp.transitions.contains_key(&owner) => {
                self.mp_transition(owner, slot)
            }
            m::RESFILE if self.mp.resfiles.contains_key(&owner) => self.mp_resfile(owner, slot),
            m::TYPEFACE => self.mp_typeface(owner, slot),
            m::HFONT if self.mp.fonts.contains_key(&owner) => self.mp_font(owner, slot),
            m::ARRAY if self.mp.arrays.contains_key(&owner) => self.mp_array(owner, slot),
            m::RICH if self.text_models.contains_key(&owner) => self.mp_rich(owner, slot),
            _ => Err(Error::Hle(HleError::Unimplemented {
                id,
                label: abi::label(id).into(),
                this,
            })),
        }
    }

    fn mp_add_listener(&mut self, owner: u32, node: u32) -> Result<u32, Error> {
        if node == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        let cancel = self.cpu.mem.read_u32(node + model_listener::CANCEL)?;
        if cancel != 0 {
            self.call_guest(cancel, &[node])?;
        }
        let hook = self.host_fn(HostFn::MpCancelListener)?;
        self.cpu
            .mem
            .write_u32(node + model_listener::CANCEL, hook)?;
        self.cpu
            .mem
            .write_u32(node + model_listener::CANCEL_DATA, owner)?;
        self.cpu.mem.write_u32(node + model_listener::NEXT, 0)?;
        self.cpu.mem.write_u32(node + model_listener::PREV, 0)?;
        if let Some(object) = self.mp.instances.get_mut(&owner) {
            object.listeners.retain(|n| *n != node);
            object.listeners.insert(0, node);
        }
        Ok(0)
    }

    pub(super) fn mp_cancel_listener(&mut self) -> Result<u32, Error> {
        let node = self.cpu.r[0];
        let owner = self.cpu.mem.read_u32(node + model_listener::CANCEL_DATA)?;
        if let Some(object) = self.mp.instances.get_mut(&owner) {
            object.listeners.retain(|n| *n != node);
        }
        self.cpu.mem.write_u32(node + model_listener::CANCEL, 0)?;
        self.cpu
            .mem
            .write_u32(node + model_listener::CANCEL_DATA, 0)?;
        Ok(0)
    }

    fn mp_notify(&mut self, owner: u32, event: u32) -> Result<(), Error> {
        let listeners = self
            .mp
            .instances
            .get(&owner)
            .map(|o| o.listeners.clone())
            .unwrap_or_default();
        for node in listeners {
            if self.cpu.mem.read_u32(node + model_listener::CANCEL_DATA)? != owner {
                continue;
            }
            let pfn = self.cpu.mem.read_u32(node + model_listener::PFN)?;
            let data = self.cpu.mem.read_u32(node + model_listener::DATA)?;
            if pfn != 0 {
                self.call_guest(pfn, &[data, event])?;
            }
        }
        Ok(())
    }

    fn mp_array(&mut self, owner: u32, slot: u32) -> Result<u32, Error> {
        match slot {
            3 => {
                let [node] = self.args()?;
                self.mp_add_listener(owner, node)
            }
            4 => {
                let [event] = self.args()?;
                self.mp_notify(owner, event)?;
                Ok(0)
            }
            5 => Ok(self.mp.arrays.get(&owner).map(|a| a.count).unwrap_or(0)),
            6 => {
                let [index, out] = self.args()?;
                let array = self.mp.arrays[&owner];
                if index >= array.count || out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let Some(item) = index
                    .checked_mul(array.stride as u32)
                    .and_then(|n| array.items.checked_add(n))
                else {
                    return Ok(g::AEE_EBADPARM);
                };
                self.cpu.mem.write_u32(out, item)?;
                Ok(0)
            }
            7 => {
                let [items, count, stride] = self.args()?;
                let stride = stride as u16;
                if count > i32::MAX as u32
                    || count != 0 && (items == 0 || stride == 0)
                    || count
                        .checked_mul(stride as u32)
                        .and_then(|n| items.checked_add(n))
                        .is_none()
                {
                    return Ok(g::AEE_EBADPARM);
                }
                let old = self
                    .mp
                    .arrays
                    .insert(
                        owner,
                        ArrayModel {
                            items,
                            count,
                            stride,
                        },
                    )
                    .unwrap_or_default()
                    .count;
                let event = self.cpu.mem.alloc(24, 4)?;
                for (off, value) in [
                    (0, 0x1001),
                    (4, owner),
                    (8, 0),
                    (12, 0),
                    (16, old),
                    (20, count),
                ] {
                    self.cpu.mem.write_u32(event + off, value)?;
                }
                let answer = self.mp_notify(owner, event);
                self.cpu.mem.free(event);
                answer?;
                Ok(0)
            }
            _ => unreachable!(),
        }
    }
}
