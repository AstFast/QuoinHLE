//! Small SDK services whose state lives with guest objects, including across snapshots.

use super::*;
use crate::charset::Charset;

pub(super) const LEGACY_LOCAL_IID: u32 = 0x0101e921;
const MAGIC: u32 = 0x53564331;
const FACE: u32 = 0x4c534631;
const DISPLAY: u32 = 1;
const LOCAL: u32 = 2;

pub(super) fn charset_query(query: &str) -> bool {
    let mut parts = query.split('>');
    parts.next().and_then(Charset::parse).is_some()
        && match parts.next() {
            Some(to) => Charset::parse(to).is_some() && parts.next().is_none(),
            None => true,
        }
}

impl Runtime {
    fn service_root(&self, kind: u32, scope: u32) -> HResult<Option<u32>> {
        for object in self
            .hle
            .object_records()
            .filter(|o| o.iface == "IQI" && o.clsid == 0 && (o.len == 0 || o.len >= 64))
        {
            let a = object.addr;
            if self.cpu.mem.read_u32(a + 8)? == MAGIC
                && self.cpu.mem.read_u32(a + 12)? == kind
                && self.cpu.mem.read_u32(a + 16)? == scope
            {
                return Ok(Some(a));
            }
        }
        Ok(None)
    }

    fn make_service_root(&mut self, kind: u32, scope: u32) -> HResult<u32> {
        if let Some(root) = self.service_root(kind, scope)? {
            return Ok(root);
        }
        let root = self
            .hle
            .new_object(&mut self.cpu.mem, "IQI", 0, 64, 4, &[])?;
        self.cpu.mem.fill(root + 8, 56, 0)?;
        for (off, value) in [(8, MAGIC), (12, kind), (16, scope)] {
            self.cpu.mem.write_u32(root + off, value)?;
        }
        Ok(root)
    }

    fn legacy_services(&self) -> bool {
        matches!(
            self.device.service_spec,
            crate::spec::SpecId::Classic1_1
                | crate::spec::SpecId::Classic1_2
                | crate::spec::SpecId::Classic2_0
                | crate::spec::SpecId::Classic3_1
        )
    }

    pub(super) fn service_legacy_vtable(&mut self, object: u32, iface: &str) -> Result<(), Error> {
        if !self.legacy_services() {
            return Ok(());
        }
        let (prefix, extra) = match iface {
            "IBacklight" => (
                9,
                vec![
                    self.host_fn(HostFn::BacklightGetContrast)?,
                    self.host_fn(HostFn::BacklightSetContrast)?,
                ],
            ),
            "IQoSSpec" => (
                11,
                vec![
                    self.host_fn(HostFn::QosLoadProfile)?,
                    self.hle
                        .vtable_named(&mut self.cpu.mem, iface)
                        .and_then(|v| self.cpu.mem.read_u32(v + 44))?,
                ],
            ),
            _ => return Ok(()),
        };
        let old = self.cpu.mem.read_u32(object)?;
        let table = self.cpu.mem.alloc((prefix + extra.len() as u32) * 4, 4)?;
        let bytes = self.cpu.mem.read_bytes(old, prefix as usize * 4)?;
        self.cpu.mem.write_bytes(table, &bytes)?;
        for (i, value) in extra.iter().enumerate() {
            self.cpu
                .mem
                .write_u32(table + (prefix + i as u32) * 4, *value)?;
        }
        self.cpu.mem.write_u32(object, table)?;
        // The table is private to this object and is reclaimed by its destructor.
        self.cpu.mem.write_u32(object + 28, table)?;
        Ok(())
    }

    pub(super) fn backlight_service(&mut self, this: u32, name: &str) -> Result<u32, Error> {
        match name {
            "QueryInterface" => {
                let [iid, out] = self.args()?;
                Ok(self.answer_qi(this, iid, out, &[g::AEECLSID_BACKLIGHT])?)
            }
            "Enable" | "Disable" => {
                self.cpu
                    .mem
                    .write_u32(this + 8, u32::from(name == "Enable"))?;
                Ok(0)
            }
            "IsEnabled" => Ok(self.cpu.mem.read_u32(this + 8)?),
            "GetBrightnessLevel" | "GetContrastLevel" => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let value = self
                    .cpu
                    .mem
                    .read_u32(this + if name == "GetBrightnessLevel" { 12 } else { 16 })?;
                self.cpu.mem.write_u32(out, value)?;
                Ok(0)
            }
            "SetBrightnessLevel" | "SetContrastLevel" => {
                let [value] = self.args()?;
                if value > 100 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(
                    this + if name == "SetBrightnessLevel" { 12 } else { 16 },
                    value,
                )?;
                Ok(0)
            }
            "GetBacklightInfo" => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                // These ranges describe the virtual device, not a physical brightness controller.
                let fields = if self.legacy_services() {
                    vec![32, 0, 100, 100, 0, 100, 50, 0x00ffffff]
                } else {
                    vec![20, 0, 100, 100, 0x00ffffff]
                };
                self.cpu.mem.read_bytes(out, fields.len() * 4)?;
                for (i, v) in fields.iter().enumerate() {
                    self.cpu.mem.write_u32(out + i as u32 * 4, *v)?;
                }
                Ok(0)
            }
            _ => Err(HleError::Unimplemented {
                id: 0,
                label: format!("IBacklight::{name}"),
                this,
            }
            .into()),
        }
    }

    fn service_ref(&mut self, object: u32, method: &str) -> Result<(), Error> {
        if object != 0 {
            self.object_ref(object, method == "AddRef")?;
        }
        Ok(())
    }

    pub(super) fn qos_spec_service(&mut self, this: u32, name: &str) -> Result<u32, Error> {
        if name == "QueryInterface" {
            let [iid, out] = self.args()?;
            return Ok(self.answer_qi(this, iid, out, &[g::AEEIID_IQoSSpec])?);
        }
        if name == "ExtFunc" {
            return Ok(g::AEE_EUNSUPPORTED);
        }
        let suffix = name.get(3..).unwrap_or("");
        let index = match suffix {
            "RxFlowSpec" => 0,
            "TxFlowSpec" => 1,
            "RxFilterSpec" => 2,
            "TxFilterSpec" => 3,
            _ => {
                return Err(HleError::Unimplemented {
                    id: 0,
                    label: format!("IQoSSpec::{name}"),
                    this,
                }
                .into())
            }
        };
        let field = this + 8 + index * 4;
        let [value] = self.args()?;
        let old = self.cpu.mem.read_u32(field)?;
        if name.starts_with("Set") {
            // Retain before replacing so self-assignment never drops the last list reference.
            self.service_ref(value, "AddRef")?;
            self.cpu.mem.write_u32(field, value)?;
            self.service_ref(old, "Release")?;
        } else {
            if value == 0 {
                return Ok(g::AEE_EBADPARM);
            }
            self.cpu.mem.write_u32(value, old)?;
        }
        Ok(0)
    }

    pub(super) fn icharsetconv(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> HResult<u32> {
        if name == "QueryInterface" {
            let [iid, out] = self.args()?;
            return self.answer_qi(this, iid, out, &[g::AEEIID_ICharsetConv]);
        }
        if self.hle.object(this).map(|o| o.iface) != Some("ICharsetConv") {
            return Ok(g::AEE_EUNSUPPORTED);
        }
        match name {
            "Initialize" => {
                let [from, to, missing] = self.args()?;
                self.cpu.mem.write_u32(this + 20, 0)?;
                if from == 0 || to == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let f = self.cpu.mem.read_cstr(from, 128)?;
                let t = self.cpu.mem.read_cstr(to, 128)?;
                let (Some(f), Some(t)) = (
                    Charset::parse(&String::from_utf8_lossy(&f)),
                    Charset::parse(&String::from_utf8_lossy(&t)),
                ) else {
                    return Ok(g::AEE_EUNSUPPORTED);
                };
                for (off, v) in [(8, f as u32), (12, t as u32), (16, missing), (20, 1)] {
                    self.cpu.mem.write_u32(this + off, v)?;
                }
                Ok(0)
            }
            "Convert" => {
                if self.cpu.mem.read_u32(this + 20)? == 0 {
                    return Ok(g::AEE_EBADSTATE);
                }
                let [ps, ns, pd, nd, nc] = self.args()?;
                if [ps, ns, pd, nd, nc].contains(&0) {
                    return Ok(g::AEE_EBADPARM);
                }
                // Validate all parameter words before changing either buffer.
                let mut src = self.cpu.mem.read_u32(ps)?;
                let mut left = self.cpu.mem.read_u32(ns)?;
                let mut dst = self.cpu.mem.read_u32(pd)?;
                let mut room = self.cpu.mem.read_u32(nd)?;
                let mut count = self.cpu.mem.read_u32(nc)?;
                if (left as i32) < 0
                    || (room as i32) < 0
                    || (left != 0 && src == 0)
                    || (room != 0 && dst == 0)
                    || src.checked_add(left).is_none()
                    || dst.checked_add(room).is_none()
                {
                    return Ok(g::AEE_EBADPARM);
                }
                let Some(from) = Charset::from_id(self.cpu.mem.read_u32(this + 8)?) else {
                    return Ok(g::AEE_EBADSTATE);
                };
                let Some(to) = Charset::from_id(self.cpu.mem.read_u32(this + 12)?) else {
                    return Ok(g::AEE_EBADSTATE);
                };
                let missing = self.cpu.mem.read_u32(this + 16)?;
                let mut result = 0;
                while left != 0 {
                    let (point, consumed) = match from.decode(&self.cpu.mem, src, left) {
                        Ok(v) => v,
                        Err(e) => {
                            result = e;
                            break;
                        }
                    };
                    let bytes = match to.encode(point).or_else(|| to.encode(missing)) {
                        Some(v) => v,
                        None => {
                            result = g::AEE_ENOSUCH;
                            break;
                        }
                    };
                    if bytes.len() > room as usize {
                        result = g::AEE_EBUFFERTOOSMALL;
                        break;
                    }
                    self.cpu.mem.write_bytes(dst, &bytes)?;
                    src += consumed;
                    left -= consumed;
                    dst += bytes.len() as u32;
                    room -= bytes.len() as u32;
                    count = count.wrapping_add(1);
                }
                for (at, value) in [(ps, src), (ns, left), (pd, dst), (nd, room), (nc, count)] {
                    self.cpu.mem.write_u32(at, value)?;
                }
                Ok(result)
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }

    pub(super) fn display_enabled_service(&self) -> HResult<u32> {
        Ok(match self.service_root(DISPLAY, 0)? {
            Some(root) => self.cpu.mem.read_u32(root + 24)?,
            None => 1,
        })
    }

    fn display_root(&mut self) -> HResult<u32> {
        if let Some(root) = self.service_root(DISPLAY, 0)? {
            return Ok(root);
        }
        let root = self.make_service_root(DISPLAY, 0)?;
        self.cpu.mem.write_u32(root + 24, 1)?;
        Ok(root)
    }

    pub(super) fn display_enable_register(&mut self) -> Result<u32, Error> {
        let [pcb] = self.args()?;
        if pcb == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        let target = self.cpu.r[0];
        if let Some(object) = self.hle.object(target) {
            if self.cpu.mem.read_u32(target + object.refs_off)? == 0 {
                return Ok(g::AEE_EBADSTATE);
            }
        }
        self.cpu.mem.read_bytes(pcb, 28)?;
        let cancel_at = abi::offset_of("_AEECallback", "pfnCancel").unwrap();
        let data_at = abi::offset_of("_AEECallback", "pCancelData").unwrap();
        let old = self.cpu.mem.read_u32(pcb + cancel_at)?;
        if old != 0 {
            self.call_guest(old, &[pcb])?;
        }
        let root = self.display_root()?;
        let node = self.heap_alloc(24)?;
        if node == 0 {
            return Ok(g::AEE_ENOMEMORY);
        }
        let serial = self
            .cpu
            .mem
            .read_u32(root + 28)?
            .checked_add(1)
            .ok_or(HleError::NotAnObject { addr: root })?;
        self.cpu.mem.write_u32(root + 28, serial)?;
        let head = self.cpu.mem.read_u32(root + 20)?;
        for (off, v) in [
            (0, head),
            (4, pcb),
            (8, self.applet),
            (12, root),
            (16, target),
            (20, serial),
        ] {
            self.cpu.mem.write_u32(node + off, v)?;
        }
        self.cpu.mem.write_u32(root + 20, node)?;
        let cancel = self.host_fn(HostFn::DisplayEnableCancel)?;
        self.cpu.mem.write_u32(pcb + cancel_at, cancel)?;
        self.cpu.mem.write_u32(pcb + data_at, node)?;
        Ok(0)
    }

    // Every guest-maintained list is walked with cycle detection rather than a trusted terminator.
    fn service_chain(&self, head: u32) -> HResult<Vec<u32>> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut node = head;
        while node != 0 {
            if !seen.insert(node) {
                return Err(HleError::NotAnObject { addr: node });
            }
            out.push(node);
            node = self.cpu.mem.read_u32(node)?;
        }
        Ok(out)
    }

    pub(super) fn display_enable_cancel(&mut self) -> Result<u32, Error> {
        let pcb = self.cpu.r[0];
        let cancel_at = abi::offset_of("_AEECallback", "pfnCancel").unwrap();
        let data_at = abi::offset_of("_AEECallback", "pCancelData").unwrap();
        let stub = self.host_fn(HostFn::DisplayEnableCancel)?;
        if self.cpu.mem.read_u32(pcb + cancel_at)? != stub {
            return Ok(0);
        }
        if let Some(root) = self.service_root(DISPLAY, 0)? {
            let nodes = self.service_chain(self.cpu.mem.read_u32(root + 20)?)?;
            let mut link = root + 20;
            for node in nodes {
                let next = self.cpu.mem.read_u32(node)?;
                if self.cpu.mem.read_u32(node + 4)? == pcb {
                    self.cpu.mem.write_u32(link, next)?;
                    self.heap_free(node);
                    break;
                }
                link = node;
            }
        }
        self.cpu.mem.write_u32(pcb + cancel_at, 0)?;
        self.cpu.mem.write_u32(pcb + data_at, 0)?;
        Ok(0)
    }

    pub(super) fn display_enable_cancel_owner(&mut self, owner: u32) -> Result<(), Error> {
        if let Some(root) = self.service_root(DISPLAY, 0)? {
            for node in self.service_chain(self.cpu.mem.read_u32(root + 20)?)? {
                if self.cpu.mem.read_u32(node + 8)? == owner {
                    let pcb = self.cpu.mem.read_u32(node + 4)?;
                    let stub = self.host_fn(HostFn::DisplayEnableCancel)?;
                    self.call_guest(stub, &[pcb])?;
                }
            }
        }
        Ok(())
    }

    /// Change the virtual display's availability. Backlight state is independent.
    pub fn set_display_enabled(&mut self, enabled: bool) -> Result<(), Error> {
        let root = self.display_root()?;
        if self.cpu.mem.read_u32(root + 24)? == u32::from(enabled) {
            return Ok(());
        }
        self.cpu.mem.write_u32(root + 24, u32::from(enabled))?;
        self.display_enable_fire(None)
    }

    fn display_enable_fire(&mut self, destroyed: Option<u32>) -> Result<(), Error> {
        let Some(root) = self.service_root(DISPLAY, 0)? else {
            return Ok(());
        };
        let mut pending = Vec::new();
        for node in self.service_chain(self.cpu.mem.read_u32(root + 20)?)? {
            let target = self.cpu.mem.read_u32(node + 16)?;
            let matches = destroyed.is_none_or(|dead| {
                target == dead
                    || self.dev_of.get(&target) == Some(&dead)
                    || self.display.destination(target).ok() == Some(dead)
            });
            if matches {
                pending.push((
                    self.cpu.mem.read_u32(node + 4)?,
                    self.cpu.mem.read_u32(node + 20)?,
                ));
            }
        }
        // Registrations remain cancellable while another notification runs. Serial numbers keep
        // a callback rearmed during this transition for the next transition, even if a node is reused.
        for (pcb, serial) in pending.into_iter().rev() {
            let mut live = None;
            for node in self.service_chain(self.cpu.mem.read_u32(root + 20)?)? {
                if self.cpu.mem.read_u32(node + 4)? == pcb
                    && self.cpu.mem.read_u32(node + 20)? == serial
                {
                    live = Some(self.cpu.mem.read_u32(node + 8)?);
                    break;
                }
            }
            if let Some(owner) = live {
                let cancel = self.host_fn(HostFn::DisplayEnableCancel)?;
                self.call_guest(cancel, &[pcb])?;
                let previous = std::mem::replace(&mut self.applet, owner);
                let result = self.resume(pcb);
                self.applet = previous;
                result?;
            }
        }
        Ok(())
    }

    pub(super) fn local_storage_query(&mut self, this: u32, iid: u32, out: u32) -> HResult<u32> {
        if out == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        self.cpu.mem.write_u32(out, 0)?;
        let existing = self.hle.object(this).map(|o| o.iface) == Some("ILocalStorage");
        if existing && self.hle.object(this).map(|o| o.clsid) == Some(iid) {
            return self.return_object(this, out);
        }
        let root = if existing {
            self.local_root(this)?
        } else {
            self.make_service_root(LOCAL, this)?
        };
        let face = self
            .hle
            .object_records()
            .find(|o| {
                o.iface == "ILocalStorage"
                    && o.clsid == iid
                    && self.cpu.mem.read_u32(o.addr + 8).ok() == Some(FACE)
                    && self.cpu.mem.read_u32(o.addr + 12).ok() == Some(root)
            })
            .map(|o| o.addr);
        if let Some(face) = face {
            return self.return_object(face, out);
        }
        let face = self
            .hle
            .new_object(&mut self.cpu.mem, "ILocalStorage", iid, 48, 4, &[])?;
        self.cpu.mem.fill(face + 8, 40, 0)?;
        self.cpu.mem.write_u32(face + 8, FACE)?;
        self.cpu.mem.write_u32(face + 12, root)?;
        self.cpu
            .mem
            .write_u32(face + 16, u32::from(iid == LEGACY_LOCAL_IID))?;
        let object = *self.hle.object(root).unwrap();
        self.change_refs(&object, 1)?;
        // Legacy Set/Clear have the same calling convention as the modern Add/Remove slots.
        self.cpu.mem.write_u32(out, face)?;
        Ok(0)
    }

    fn local_root(&self, face: u32) -> HResult<u32> {
        if self.cpu.mem.read_u32(face + 8)? == FACE {
            Ok(self.cpu.mem.read_u32(face + 12)?)
        } else {
            Ok(face)
        }
    }

    pub(super) fn local_storage_service(&mut self, this: u32, name: &str) -> Result<u32, Error> {
        if name == "QueryInterface" {
            let [iid, out] = self.args()?;
            let own = self
                .hle
                .object(this)
                .map(|o| o.clsid)
                .unwrap_or(g::AEEIID_LOCALSTORAGE);
            return Ok(self.answer_qi(this, iid, out, &[own])?);
        }
        let root = self.local_root(this)?;
        let legacy =
            self.cpu.mem.read_u32(this + 8)? == FACE && self.cpu.mem.read_u32(this + 16)? != 0;
        let name = match (legacy, name) {
            (true, "Add") => "Set",
            (true, "Remove") => "Clear",
            _ => name,
        };
        match name {
            "Get" => {
                let [key, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                let head = self.cpu.mem.read_u32(root + if legacy { 24 } else { 20 })?;
                for node in self.service_chain(head)? {
                    if self.cpu.mem.read_u32(node + 4)? == key {
                        let value = if legacy {
                            self.cpu.mem.read_u32(node + 8)?
                        } else {
                            node
                        };
                        self.cpu.mem.write_u32(out, value)?;
                        return Ok(0);
                    }
                }
                Ok(g::AEE_ENOSUCH)
            }
            "Add" => {
                let [key, entry] = self.args()?;
                if entry == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.read_bytes(entry, 16)?;
                let head = self.cpu.mem.read_u32(root + 20)?;
                let faces: Vec<u32> = self
                    .hle
                    .object_records()
                    .filter(|o| o.iface == "ILocalStorage")
                    .map(|o| o.addr)
                    .collect();
                for face in faces {
                    let owner = self.local_root(face)?;
                    if self
                        .service_chain(self.cpu.mem.read_u32(owner + 20)?)?
                        .contains(&entry)
                    {
                        return Ok(g::AEE_EALREADY);
                    }
                }
                for (off, v) in [(0, head), (4, key), (8, root), (12, 0)] {
                    self.cpu.mem.write_u32(entry + off, v)?;
                }
                self.cpu.mem.write_u32(root + 20, entry)?;
                Ok(0)
            }
            "Remove" => {
                let [entry] = self.args()?;
                let mut link = root + 20;
                for node in self.service_chain(self.cpu.mem.read_u32(link)?)? {
                    if node == entry {
                        let next = self.cpu.mem.read_u32(node)?;
                        self.cpu.mem.write_u32(link, next)?;
                        self.cpu.mem.fill(node, 16, 0)?;
                        break;
                    }
                    link = node;
                }
                Ok(0)
            }
            "Set" | "Clear" => {
                let key = self.arg(1)?;
                let value = if name == "Set" { self.arg(2)? } else { 0 };
                let mut link = root + 24;
                for node in self.service_chain(self.cpu.mem.read_u32(link)?)? {
                    if self.cpu.mem.read_u32(node + 4)? == key {
                        if name == "Set" {
                            self.cpu.mem.write_u32(node + 8, value)?;
                        } else {
                            let next = self.cpu.mem.read_u32(node)?;
                            self.cpu.mem.write_u32(link, next)?;
                            self.heap_free(node);
                        }
                        return Ok(0);
                    }
                    link = node;
                }
                if name == "Clear" {
                    return Ok(0);
                }
                let node = self.heap_alloc(12)?;
                if node == 0 {
                    return Ok(g::AEE_ENOMEMORY);
                }
                let head = self.cpu.mem.read_u32(root + 24)?;
                for (off, v) in [(0, head), (4, key), (8, value)] {
                    self.cpu.mem.write_u32(node + off, v)?;
                }
                self.cpu.mem.write_u32(root + 24, node)?;
                Ok(0)
            }
            "Lock" => self.local_lock(root),
            "Unlock" => self.local_unlock(root),
            _ => Err(HleError::Unimplemented {
                id: 0,
                label: format!("ILocalStorage::{name}"),
                this,
            }
            .into()),
        }
    }

    fn local_lock(&mut self, root: u32) -> Result<u32, Error> {
        let thread = self.running_thread;
        if self.cpu.mem.read_u32(root + 28)? == 0 || self.cpu.mem.read_u32(root + 32)? == thread {
            let depth = self
                .cpu
                .mem
                .read_u32(root + 36)?
                .checked_add(1)
                .ok_or(HleError::NotAnObject { addr: root })?;
            self.cpu.mem.write_u32(root + 28, 1)?;
            self.cpu.mem.write_u32(root + 32, thread)?;
            self.cpu.mem.write_u32(root + 36, depth)?;
            return Ok(0);
        }
        if let Some(idx) = self.thread_index(thread) {
            let cb = self.thread_resume_cbk(idx)?;
            if cb == 0 {
                return Err(HleError::NotAnObject { addr: thread }.into());
            }
            let node = self.heap_alloc(12)?;
            if node == 0 {
                return Err(HleError::NotAnObject { addr: root }.into());
            }
            for (off, v) in [(0, 0), (4, thread), (8, cb)] {
                self.cpu.mem.write_u32(node + off, v)?;
            }
            let mut link = root + 40;
            for n in self.service_chain(self.cpu.mem.read_u32(link)?)? {
                link = n;
            }
            self.cpu.mem.write_u32(link, node)?;
            self.threads[idx].state = ThreadState::Suspended;
            self.thread_yield = Some(thread);
            return Ok(0);
        }
        // A primordial caller cannot be parked as an IThread. Run the owning thread's queued
        // continuation; if none can make progress, report the deadlock rather than grant a false lock.
        let mut turns = 0u32;
        while self.cpu.mem.read_u32(root + 28)? != 0 {
            // A continuation already in an outer dispatch batch may own this lock.
            // Consume it without replacing the rest of that batch.
            let ran = if let Some(pcb) = self.dispatcher.next_in_batch() {
                self.dispatcher_unstamp(pcb)?;
                self.resume(pcb)?;
                1
            } else {
                self.dispatcher_turn()?
            };
            turns += 1;
            if ran == 0 && turns < 1024 {
                let when = self
                    .dispatcher
                    .waiting
                    .iter()
                    .map(|(_, when)| *when)
                    .chain(
                        self.timers
                            .iter()
                            .filter(|t| owned(t.owner, self.applet))
                            .map(|t| t.due),
                    )
                    .filter(|when| *when > self.clock_ms)
                    .min();
                if let Some(when) = when {
                    self.clock_ms = when;
                    self.service_due_shell_timers()?;
                    continue;
                }
            }
            if ran == 0 || turns >= 1024 {
                return Err(HleError::Unimplemented {
                    id: 0,
                    label: "ILocalStorage::Lock: deadlocked primordial thread".into(),
                    this: root,
                }
                .into());
            }
        }
        self.local_lock(root)
    }

    fn local_unlock(&mut self, root: u32) -> Result<u32, Error> {
        if self.cpu.mem.read_u32(root + 28)? == 0
            || self.cpu.mem.read_u32(root + 32)? != self.running_thread
        {
            return Err(HleError::Unimplemented {
                id: 0,
                label: "ILocalStorage::Unlock: caller does not own lock".into(),
                this: root,
            }
            .into());
        }
        let depth = self
            .cpu
            .mem
            .read_u32(root + 36)?
            .checked_sub(1)
            .ok_or(HleError::NotAnObject { addr: root })?;
        self.cpu.mem.write_u32(root + 36, depth)?;
        if depth != 0 {
            return Ok(0);
        }
        self.cpu.mem.write_u32(root + 28, 0)?;
        for node in self.service_chain(self.cpu.mem.read_u32(root + 40)?)? {
            let next = self.cpu.mem.read_u32(node)?;
            let thread = self.cpu.mem.read_u32(node + 4)?;
            let cb = self.cpu.mem.read_u32(node + 8)?;
            self.cpu.mem.write_u32(root + 40, next)?;
            self.heap_free(node);
            if self
                .thread_index(thread)
                .is_some_and(|i| self.threads[i].state == ThreadState::Suspended)
            {
                self.cpu.mem.write_u32(root + 28, 1)?;
                self.cpu.mem.write_u32(root + 32, thread)?;
                self.cpu.mem.write_u32(root + 36, 1)?;
                self.dispatcher_resume(cb, false)?;
                break;
            }
        }
        Ok(0)
    }

    pub(super) fn service_died(&mut self, this: u32, iface: &str) -> Result<(), Error> {
        self.settings_registration_died(this)?;
        self.display_enable_fire(Some(this))?;
        if iface == "IQoSSpec" {
            for off in [8, 12, 16, 20] {
                let list = self.cpu.mem.read_u32(this + off)?;
                self.cpu.mem.write_u32(this + off, 0)?;
                self.service_ref(list, "Release")?;
            }
        }
        if matches!(iface, "IQoSSpec" | "IBacklight") {
            let table = self.cpu.mem.read_u32(this + 28)?;
            if table != 0 {
                self.cpu.mem.free(table);
            }
        }
        if iface == "ILocalStorage" && self.cpu.mem.read_u32(this + 8)? == FACE {
            let root = self.local_root(this)?;
            let table = self.cpu.mem.read_u32(this + 44)?;
            if table != 0 {
                self.cpu.mem.free(table);
            }
            self.service_ref(root, "Release")?;
        }
        if iface == "IQI"
            && self.cpu.mem.read_u32(this + 8)? == MAGIC
            && self.cpu.mem.read_u32(this + 12)? == LOCAL
        {
            for off in [24, 40] {
                for node in self.service_chain(self.cpu.mem.read_u32(this + off)?)? {
                    self.heap_free(node);
                }
            }
        }
        if let Some(root) = self.service_root(LOCAL, this)? {
            self.cpu.mem.write_u32(root + 16, 0)?;
            self.service_ref(root, "Release")?;
        }
        Ok(())
    }
}
