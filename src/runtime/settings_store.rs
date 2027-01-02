use super::*;
use std::collections::BTreeMap;

const VIEW: u32 = 0x53545631;
const REGISTRATION: u32 = 0x53545231;
const MAX_STORE: usize = 1024 * 1024;
type Tree = BTreeMap<String, Option<String>>;

fn below(parent: &str, key: &str) -> bool {
    parent.is_empty()
        || key == parent
        || key.strip_prefix(parent).is_some_and(|s| s.starts_with('/'))
}

fn exists(tree: &Tree, key: &str) -> bool {
    key.is_empty() || tree.keys().any(|k| below(key, k))
}

fn children(tree: &Tree, key: &str) -> Vec<String> {
    let mut names = BTreeMap::<String, bool>::new();
    for k in tree.keys().filter(|k| k.as_str() != key && below(key, k)) {
        let tail = if key.is_empty() {
            k.as_str()
        } else {
            &k[key.len() + 1..]
        };
        let (name, is_tree) = match tail.split_once('/') {
            Some((n, _)) => (n, true),
            None => (tail, false),
        };
        names
            .entry(name.to_owned())
            .and_modify(|b| *b |= is_tree)
            .or_insert(is_tree);
    }
    names
        .into_iter()
        .map(|(n, t)| if t { n + "/" } else { n })
        .collect()
}

impl Runtime {
    pub(super) fn create_settingsreg(&mut self, out: u32) -> Result<u32, Error> {
        self.create_settings_view("", out)
    }

    fn create_settings_view(&mut self, prefix: &str, out: u32) -> Result<u32, Error> {
        if out == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        let table = self.hle.vtable(&mut self.cpu.mem, abi::SETTINGS_IFACE)?;
        let object = self.hle.new_object_with_vtable(
            &mut self.cpu.mem,
            "ISettings",
            AEECLSID_SETTINGSREG,
            table,
            17 + prefix.len() as u32,
            4,
        )?;
        self.cpu.mem.write_u32(object + 8, VIEW)?;
        self.cpu.mem.write_u32(object + 12, prefix.len() as u32)?;
        self.cpu.mem.write_bytes(object + 16, prefix.as_bytes())?;
        self.cpu
            .mem
            .write_u8(object + 16 + prefix.len() as u32, 0)?;
        self.cpu.mem.write_u32(out, object)?;
        Ok(g::AEE_SUCCESS)
    }

    fn settings_key(&self, object: u32, key: u32) -> Result<Option<String>, Error> {
        if key == 0 {
            return Ok(None);
        }
        let mut prefix = if self.cpu.mem.read_u32(object + 8)? == VIEW {
            String::from_utf8(self.cpu.mem.read_cstr(object + 16, 4097)?).map_err(|_| {
                HleError::Unsupported {
                    what: "invalid settings subtree encoding".into(),
                }
            })?
        } else {
            String::new()
        };
        let bytes = self.cpu.mem.read_cstr(key, 4097)?;
        let Ok(key) = std::str::from_utf8(&bytes) else {
            return Ok(None);
        };
        if key.len() > 4096 {
            return Ok(None);
        }
        for part in key.split('/').filter(|p| !p.is_empty() && *p != ".") {
            if part == ".." {
                return Ok(None);
            }
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
        }
        if prefix.len() > 4096 {
            return Ok(None);
        }
        Ok(Some(prefix))
    }

    fn settings_file(&self) -> String {
        format!(".quoin-settings-{:08x}.bin", self.app_cls)
    }

    fn settings_read(&mut self) -> Result<Tree, u32> {
        let file = self.settings_file();
        if self.volume.info(&file).is_none() {
            return Ok(Tree::new());
        }
        let open = self.volume.open(&file, g::_OFM_READ)?;
        let bytes = self.volume.read(&open, MAX_STORE as u32 + 1);
        if bytes.len() > MAX_STORE || !bytes.starts_with(b"QSET\x01") {
            return Err(g::AEE_EINVALIDFORMAT);
        }
        let mut at = 5usize;
        let word = |at: &mut usize| -> Result<u32, u32> {
            let data = bytes.get(*at..*at + 4).ok_or(g::AEE_EINVALIDFORMAT)?;
            *at += 4;
            Ok(u32::from_le_bytes(data.try_into().unwrap()))
        };
        let count = word(&mut at)?;
        if count > 4096 {
            return Err(g::AEE_EINVALIDFORMAT);
        }
        let mut tree = Tree::new();
        for _ in 0..count {
            let n = word(&mut at)? as usize;
            if n > 4096 {
                return Err(g::AEE_EINVALIDFORMAT);
            }
            let key = std::str::from_utf8(bytes.get(at..at + n).ok_or(g::AEE_EINVALIDFORMAT)?)
                .map_err(|_| g::AEE_EINVALIDFORMAT)?
                .to_owned();
            at += n;
            let n = word(&mut at)?;
            let value = if n == u32::MAX {
                None
            } else {
                let n = n as usize;
                if n > 64 * 1024 {
                    return Err(g::AEE_EINVALIDFORMAT);
                }
                let value =
                    std::str::from_utf8(bytes.get(at..at + n).ok_or(g::AEE_EINVALIDFORMAT)?)
                        .map_err(|_| g::AEE_EINVALIDFORMAT)?
                        .to_owned();
                at += n;
                Some(value)
            };
            if tree.insert(key, value).is_some() {
                return Err(g::AEE_EINVALIDFORMAT);
            }
        }
        if at != bytes.len() {
            return Err(g::AEE_EINVALIDFORMAT);
        }
        Ok(tree)
    }

    fn settings_write(&mut self, tree: &Tree) -> Result<(), u32> {
        if tree.len() > 4096 {
            return Err(g::AEE_ENOMEMORY);
        }
        let mut bytes = b"QSET\x01".to_vec();
        bytes.extend_from_slice(&(tree.len() as u32).to_le_bytes());
        for (key, value) in tree {
            bytes.extend_from_slice(&(key.len() as u32).to_le_bytes());
            bytes.extend_from_slice(key.as_bytes());
            bytes.extend_from_slice(
                &value
                    .as_ref()
                    .map(|v| v.len() as u32)
                    .unwrap_or(u32::MAX)
                    .to_le_bytes(),
            );
            if let Some(v) = value {
                bytes.extend_from_slice(v.as_bytes());
            }
            if bytes.len() > MAX_STORE {
                return Err(g::AEE_ENOMEMORY);
            }
        }
        let mut open = self
            .volume
            .open(&self.settings_file(), g::_OFM_CREATE | g::_OFM_READWRITE)?;
        if self.volume.write(&mut open, &bytes)? != bytes.len() as u32 {
            return Err(g::AEE_EFAILED);
        }
        if self.volume.truncate(&mut open, bytes.len() as u32) {
            return Err(g::AEE_EFAILED);
        }
        Ok(())
    }

    pub(super) fn settings_registration(&self, object: u32) -> HResult<bool> {
        Ok(self
            .hle
            .object(object)
            .is_some_and(|o| o.iface == "IQI" && o.clsid == 0 && o.len >= 25)
            && self.cpu.mem.read_u32(object + 8)? == REGISTRATION)
    }

    pub(super) fn settings_registration_died(&mut self, object: u32) -> Result<(), Error> {
        if self.settings_registration(object)? {
            let signal = self.cpu.mem.read_u32(object + 12)?;
            self.cpu.mem.write_u32(object + 8, 0)?;
            self.object_ref(signal, false)?;
        }
        Ok(())
    }

    fn settings_changed(&mut self, changed: &[String]) -> Result<(), Error> {
        let objects: Vec<_> = self
            .hle
            .object_records()
            .filter(|o| o.iface == "IQI" && o.clsid == 0 && o.len >= 25)
            .map(|o| o.addr)
            .collect();
        for object in objects {
            if !self.settings_registration(object)? {
                continue;
            }
            let scope = self.cpu.mem.read_u32(object + 16)?;
            if scope != self.app_cls {
                continue;
            }
            let bytes = self.cpu.mem.read_cstr(object + 24, 4097)?;
            let Ok(key) = std::str::from_utf8(&bytes) else {
                continue;
            };
            if !changed.iter().any(|k| below(key, k)) {
                continue;
            }
            let signal = self.cpu.mem.read_u32(object + 12)?;
            self.signal_notify(signal)?;
        }
        Ok(())
    }

    fn settings_string_out(
        &mut self,
        value: &str,
        out: u32,
        room: i32,
        required: u32,
    ) -> HResult<u32> {
        if room < 0 || room > 0 && out == 0 {
            return Ok(g::AEE_EBADPARM);
        }
        if required != 0 {
            self.cpu.mem.write_u32(required, value.len() as u32 + 1)?;
        }
        if room > 0 {
            let n = value.len().min(room as usize - 1);
            self.cpu.mem.write_bytes(out, &value.as_bytes()[..n])?;
            self.cpu.mem.write_u8(out + n as u32, 0)?;
        }
        Ok(g::AEE_SUCCESS)
    }

    pub(super) fn settings_call(&mut self, id: u32) -> Result<u32, Error> {
        let this = self.cpu.r[0];
        let slot = abi::slot_of_method_id(id);
        if self.hle.object(this).is_none() {
            return Err(HleError::NotAnObject { addr: this }.into());
        }
        match slot {
            settings::ADD_REF => {
                return self
                    .hle
                    .change_refs(&mut self.cpu.mem, this, 1)
                    .map_err(Error::Hle)
            }
            settings::RELEASE => {
                let refs = self.hle.change_refs(&mut self.cpu.mem, this, -1)?;
                if refs == 0 {
                    self.hle.forget(this);
                }
                return Ok(refs);
            }
            settings::QUERY_INTERFACE => {
                let [iid, out] = self.args()?;
                return Ok(self.answer_qi(this, iid, out, &[AEEIID_ISETTINGS, g::AEEIID_IQI])?);
            }
            _ => {}
        }
        let pointer = self.arg(1)?;
        let Some(key) = self.settings_key(this, pointer)? else {
            return Ok(if pointer == 0 {
                g::AEE_EBADITEM
            } else {
                g::AEE_EBADPARM
            });
        };
        let mut tree = match self.settings_read() {
            Ok(t) => t,
            Err(e) => return Ok(e),
        };
        match slot {
            settings::GET => {
                let [_, out, room, required] = self.args()?;
                if !exists(&tree, &key) {
                    if required != 0 {
                        self.cpu.mem.write_u32(required, 0)?;
                    }
                    return Ok(g::AEE_EBADITEM);
                }
                let value = tree.get(&key).and_then(|v| v.as_deref()).unwrap_or("");
                Ok(self.settings_string_out(value, out, room as i32, required)?)
            }
            settings::SET | settings::DELETE | settings::RESET => {
                let changed = if slot == settings::SET {
                    let p = self.arg(2)?;
                    let value = if p == 0 {
                        None
                    } else {
                        let bytes = self.cpu.mem.read_cstr(p, 64 * 1024 + 1)?;
                        if bytes.len() > 64 * 1024 {
                            return Ok(g::AEE_EBADPARM);
                        }
                        let Ok(s) = String::from_utf8(bytes) else {
                            return Ok(g::AEE_EBADPARM);
                        };
                        Some(s)
                    };
                    if tree.get(&key) == Some(&value) {
                        return Ok(g::AEE_SUCCESS);
                    }
                    tree.insert(key.clone(), value);
                    vec![key]
                } else {
                    if !exists(&tree, &key) {
                        return Ok(g::AEE_EBADITEM);
                    }
                    // This provider has an empty default set: resetting removes dynamic nodes.
                    let changed: Vec<_> = tree.keys().filter(|k| below(&key, k)).cloned().collect();
                    tree.retain(|k, _| !below(&key, k));
                    changed
                };
                if let Err(code) = self.settings_write(&tree) {
                    return Ok(code);
                }
                self.settings_changed(&changed)?;
                Ok(g::AEE_SUCCESS)
            }
            settings::ON_CHANGE => {
                let [_, signal, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                if !exists(&tree, &key) {
                    return Ok(g::AEE_EBADITEM);
                }
                if signal == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.object_ref(signal, true)?;
                let object = match self.hle.new_object(
                    &mut self.cpu.mem,
                    "IQI",
                    0,
                    25 + key.len() as u32,
                    4,
                    &[],
                ) {
                    Ok(o) => o,
                    Err(e) => {
                        self.object_ref(signal, false)?;
                        return Err(e.into());
                    }
                };
                for (offset, value) in [
                    (8, REGISTRATION),
                    (12, signal),
                    (16, self.app_cls),
                    (20, key.len() as u32),
                ] {
                    self.cpu.mem.write_u32(object + offset, value)?;
                }
                self.cpu.mem.write_bytes(object + 24, key.as_bytes())?;
                self.cpu.mem.write_u8(object + 24 + key.len() as u32, 0)?;
                self.cpu.mem.write_u32(out, object)?;
                Ok(g::AEE_SUCCESS)
            }
            settings::GET_NUM_CHILDREN => {
                let out = self.arg(2)?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                if !exists(&tree, &key) {
                    return Ok(g::AEE_EBADITEM);
                }
                self.cpu
                    .mem
                    .write_u32(out, children(&tree, &key).len() as u32)?;
                Ok(g::AEE_SUCCESS)
            }
            settings::GET_CHILD_NAME => {
                let [_, index, out, room, required] = self.args()?;
                let children = children(&tree, &key);
                let Some(child) = index.checked_sub(1).and_then(|i| children.get(i as usize))
                else {
                    if required != 0 {
                        self.cpu.mem.write_u32(required, 0)?;
                    }
                    return Ok(g::AEE_EBADITEM);
                };
                Ok(self.settings_string_out(child, out, room as i32, required)?)
            }
            settings::GET_SUB_TREE => {
                let out = self.arg(2)?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, 0)?;
                if !exists(&tree, &key) {
                    return Ok(g::AEE_EBADITEM);
                }
                let prefix = self.cpu.mem.read_cstr(this + 16, 4097)?;
                if prefix == key.as_bytes() {
                    return Ok(self.return_object(this, out)?);
                }
                self.create_settings_view(&key, out)
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: abi::label(id).into(),
                this,
            }
            .into()),
        }
    }
}
