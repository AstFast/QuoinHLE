//! Wi-Fi: the `IWIFI` / `IWIFIOpts` classes a pack creates to read and store WLAN profiles.
//!
//! The BREW side of this is a configuration store: a profile is a set of `WIFIOpt` entries
//! (`{ int32 nId; void *pVal; }` — an `xOpt` with the `WIFI_OPT_*` id space), and the interface
//! loads one profile into an options object, lets the caller edit it, and commits it back. Profile
//! id 0 is the one in use; committing to it applies the settings.
//!
//! Where the values come from is the platform's business, not the HLE's: [`RadioHost`] is the seam a
//! manager fills with the machine's real WLAN state, and [`NoRadio`] is what a run without one
//! answers — no profiles, and a `LoadOptions` of `ENOSUCH` for every id. Keeping the store here means
//! the wire format (`xOpt`, AECHAR strings, the id ranges) is parsed once, by the side that has to
//! get it right for every platform.

use std::collections::HashMap;

use crate::abi::generated as g;
use crate::hle::{Error as HleError, HResult};
use crate::mem::{MResult, Mem};

/// `WIFI_OPT_32BIT` — `WEBOPT_32BIT` plus the Wi-Fi offset the header reserves. `nId` in this range
/// carries a 32-bit quantity in `pVal`.
pub const OPT_32BIT: i32 = 0x0002_1800;

/// `WIFI_OPT_SZ` — the range whose `pVal` points at an AECHAR (UTF-16, NUL-terminated) string.
pub const OPT_SZ: i32 = 0x0001_1800;

/// `AEEWIFI_OPT_PROFILE_ID`: which profile an option entry belongs to. Zero is the active one.
pub const OPT_PROFILE_ID: i32 = OPT_32BIT;
pub const OPT_TECH: i32 = OPT_32BIT + 1;
pub const OPT_BANDPREF: i32 = OPT_32BIT + 2;
pub const OPT_CHANNEL: i32 = OPT_32BIT + 3;
pub const OPT_GROUPS: i32 = OPT_32BIT + 4;
pub const OPT_WLAN_MODE: i32 = OPT_32BIT + 5;
pub const OPT_ENCRYPTION: i32 = OPT_32BIT + 6;
pub const OPT_AUTHENTICATION: i32 = OPT_32BIT + 7;
pub const OPT_MOB_IP_PROFILE_ID: i32 = OPT_32BIT + 8;
pub const OPT_WEP_KEY_ID: i32 = OPT_32BIT + 9;
pub const OPT_LISTEN_INTERVAL: i32 = OPT_32BIT + 10;
pub const OPT_PREAMBLE_TYPE: i32 = OPT_32BIT + 11;
pub const OPT_RTS_THRESHOLD: i32 = OPT_32BIT + 12;
pub const OPT_SCAN_TIMING: i32 = OPT_32BIT + 13;
pub const OPT_FRAGMENTATION_THRESHOLD: i32 = OPT_32BIT + 14;
pub const OPT_DHCP_ENABLED: i32 = OPT_32BIT + 15;
pub const OPT_IP_TYPE: i32 = OPT_32BIT + 16;
pub const OPT_SSID: i32 = OPT_SZ;
pub const OPT_WEP_KEY: i32 = OPT_SZ + 1;
pub const OPT_STATIC_IP: i32 = OPT_SZ + 4;
pub const OPT_DNS_ADDRESS: i32 = OPT_SZ + 5;
pub const OPT_SUBNET_MASK: i32 = OPT_SZ + 6;
pub const OPT_DEFAULT_GATEWAY: i32 = OPT_SZ + 7;

/// One option's value, in the shape its id range names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiValue {
    /// A 32-bit quantity (`WIFI_OPT_32BIT`).
    U32(u32),
    /// An AECHAR string (`WIFI_OPT_SZ`).
    Text(String),
}

/// Whether `id` is in the 32-bit range.
pub fn is_u32_opt(id: i32) -> bool {
    (OPT_32BIT..OPT_32BIT + 0x100).contains(&id)
}

/// Whether `id` is in the string range.
pub fn is_text_opt(id: i32) -> bool {
    (OPT_SZ..OPT_SZ + 0x100).contains(&id)
}

/// One live `IBTSPPClient`: the stream the host opened on its behalf, and the state the header's
/// `AEEBTSPP_ST_*` names.
#[derive(Debug, Clone)]
pub struct SppState {
    /// The host's stream handle; zero when nothing is connected.
    pub link: u32,
    pub state: u32,
    pub result: i32,
    pub channel: u32,
    pub address: [u8; 6],
    /// The `BTSPPConfig` the title last committed, kept byte for byte.
    pub config: [u8; 8],
}

impl Default for SppState {
    fn default() -> Self {
        Self {
            link: 0,
            state: g::AEEBTSPP_ST_CLOSED,
            result: 0,
            channel: 0,
            address: [0; 6],
            config: [0; 8],
        }
    }
}

/// One `IBTSIOPort` from the 2.x/3.1.2 API: the stream a master-mode `Open` created, and the state
/// word `GetState` reports.
#[derive(Debug, Clone)]
pub struct OldSpp {
    pub link: u32,
    pub state: u32,
    pub error: i32,
}

impl Default for OldSpp {
    fn default() -> Self {
        Self {
            link: 0,
            state: g::AEEBT_ST_CLOSED,
            error: 0,
        }
    }
}

/// One Bluetooth device, as the manager knows it: an address, the friendly name, and the two flags
/// a title asks about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtDevice {
    pub address: [u8; 6],
    pub name: String,
    /// The class-of-device word; zero when the manager does not know it.
    pub class_of_device: u32,
    /// A device the machine has paired with.
    pub paired: bool,
    /// Currently connected (a title that wants an SPP peer has to see this).
    pub connected: bool,
}

/// A profile's options, as an ordered-free set keyed by option id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WifiOptions {
    entries: HashMap<i32, WifiValue>,
}

impl WifiOptions {
    pub fn get(&self, id: i32) -> Option<&WifiValue> {
        self.entries.get(&id)
    }

    pub fn set(&mut self, id: i32, value: WifiValue) {
        self.entries.insert(id, value);
    }

    pub fn remove(&mut self, id: i32) {
        self.entries.remove(&id);
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The entries, for a platform that has to hand them over in its own shape.
    pub fn iter(&self) -> impl Iterator<Item = (&i32, &WifiValue)> {
        self.entries.iter()
    }

    /// Read one `WIFIOpt` the caller built: `{ int32 nId; void *pVal; }`.
    ///
    /// An id in neither range is refused: the header's two ranges are the whole contract, and
    /// guessing at the size of a value outside them is how a store ends up copying a word it does
    /// not own.
    pub fn read_opt(mem: &Mem, at: u32) -> MResult<Option<(i32, WifiValue)>> {
        let id = mem.read_u32(at)? as i32;
        let ptr = mem.read_u32(at + 4)?;
        if is_u32_opt(id) {
            let value = if ptr == 0 { 0 } else { mem.read_u32(ptr)? };
            Ok(Some((id, WifiValue::U32(value))))
        } else if is_text_opt(id) {
            let units = if ptr == 0 {
                Vec::new()
            } else {
                mem.read_u16str(ptr, MAX_TEXT)?
            };
            let text: String = units
                .into_iter()
                .map(|unit| char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'))
                .collect();
            Ok(Some((id, WifiValue::Text(text))))
        } else {
            Ok(None)
        }
    }

    /// Fill one `WIFIOpt` the caller handed over: only `pVal` is written, because `nId` is the
    /// caller's own word and a store has no business rewriting the question.
    pub fn write_opt(mem: &mut Mem, at: u32, value: &WifiValue) -> MResult<()> {
        let ptr = mem.read_u32(at + 4)?;
        if ptr == 0 {
            return Ok(());
        }
        match value {
            WifiValue::U32(word) => mem.write_u32(ptr, *word),
            WifiValue::Text(text) => {
                let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                mem.write_u16str(ptr, &units)
            }
        }
    }
}

impl super::Runtime {
    /// `IWIFI`: the profile store and the two enumeration doors.
    pub(crate) fn iwifi(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[])?)
            }
            "LoadOptions" => {
                let [profile, opts] = self.args()?;
                if opts == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                match self.radio.wifi_load(profile) {
                    Some(options) => {
                        self.wifi_options.insert(opts, options);
                        Ok(g::AEE_SUCCESS)
                    }
                    // `ENOSUCH`: "a set of options with the given ID does not exist", which is
                    // exactly a machine with no profile under that id.
                    None => Ok(g::AEE_ENOSUCH),
                }
            }
            "CommitOptions" => {
                let [profile, opts] = self.args()?;
                if opts == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let options = self.wifi_options.get(&opts).cloned().unwrap_or_default();
                if self.radio.wifi_commit(profile, &options) {
                    Ok(g::AEE_SUCCESS)
                } else {
                    // "EUNSUPPORTED: Used if we do not support multiple profiles." A machine with
                    // no radio manager cannot store one at all, which is the same answer at this
                    // interface's resolution.
                    Ok(g::AEE_EUNSUPPORTED)
                }
            }
            "GetStatistics" => {
                let [stats] = self.args()?;
                if stats == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.write_wifi_statistics(stats)?;
                Ok(g::AEE_SUCCESS)
            }
            "EnumProfileInit" => {
                self.wifi_profiles = self.radio.wifi_profiles();
                self.wifi_cursor = 0;
                Ok(g::AEE_SUCCESS)
            }
            "EnumNextProfile" => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                match self.wifi_profiles.get(self.wifi_cursor).copied() {
                    Some(profile) => {
                        self.wifi_cursor += 1;
                        self.cpu.mem.write_u32(out, profile)?;
                        Ok(g::AEE_SUCCESS)
                    }
                    None => Ok(g::AEE_ENOSUCH),
                }
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }

    /// `AEEWIFIStatistics`, filled from the platform's counters. `dwSize` is the caller's own
    /// contract — it names how much of the struct it can take — and this host's struct is the only
    /// one it writes.
    fn write_wifi_statistics(&mut self, at: u32) -> HResult<()> {
        let size = crate::abi::struct_info("AEEWIFIStatistics")
            .map(|info| info.size)
            .unwrap_or(12);
        let (tx, rx) = self.radio.wifi_statistics();
        let dw_size = crate::abi::offset_of("AEEWIFIStatistics", "dwSize").expect("in the tables");
        let tx_at = crate::abi::offset_of("AEEWIFIStatistics", "tx_bytes").expect("in the tables");
        let rx_at = crate::abi::offset_of("AEEWIFIStatistics", "rx_bytes").expect("in the tables");
        self.cpu
            .mem
            .write_u32(at + dw_size, size as u32)?;
        self.cpu.mem.write_u32(at + tx_at, tx)?;
        self.cpu.mem.write_u32(at + rx_at, rx)?;
        Ok(())
    }

    /// `IWIFIOpts`: the editing face of one options object.
    pub(crate) fn iwifi_opts(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[])?)
            }
            "AddOpt" => {
                let [opt] = self.args()?;
                if opt == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                match WifiOptions::read_opt(&self.cpu.mem, opt)? {
                    Some((opt_id, value)) => {
                        self.wifi_options
                            .entry(this)
                            .or_default()
                            .set(opt_id, value);
                        Ok(g::AEE_SUCCESS)
                    }
                    // An id in neither of the header's ranges is not an option this store can hold.
                    None => Ok(g::AEE_EBADPARM),
                }
            }
            "RemoveOpt" => {
                let [opt_id] = self.args()?;
                if let Some(options) = self.wifi_options.get_mut(&this) {
                    options.remove(opt_id as i32);
                }
                Ok(g::AEE_SUCCESS)
            }
            "GetOpt" => {
                let [opt_id, opt] = self.args()?;
                if opt == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                match self
                    .wifi_options
                    .get(&this)
                    .and_then(|options| options.get(opt_id as i32))
                    .cloned()
                {
                    Some(value) => {
                        let mem = &mut self.cpu.mem;
                        WifiOptions::write_opt(mem, opt, &value)?;
                        Ok(g::AEE_SUCCESS)
                    }
                    None => Ok(g::AEE_ENOSUCH),
                }
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }
}

/// `IBT`: the command channel a title uses for the driver-level questions. The commands this host
/// can answer without a remote device are the two the header defines over the local state —
/// `AEEBT_CMD_GET_RADIO_STATE` and `AEEBT_CMD_GET_LOCAL_INFO` — and the rest are refused by name.
impl super::Runtime {
    pub(crate) fn ibt(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEEIID_BT])?)
            }
            "Command" => {
                let [cmd, _callback, _input, _in_size, output, out_size] = self.args::<6>()?;
                match cmd as u32 {
                    g::AEEBT_CMD_GET_RADIO_STATE => {
                        if output == 0 || out_size < 4 {
                            return Ok(g::AEE_EBADPARM);
                        }
                        let state = self.radio.bt_radio();
                        self.cpu.mem.write_u32(output, state)?;
                        Ok(g::AEE_SUCCESS)
                    }
                    // The local identity: an address, the LMP words and the class of device. This
                    // host has no adapter identity to report, so the struct is zero — the same
                    // "unknown, not invented" answer `GetLocalSettings` gives.
                    g::AEEBT_CMD_GET_LOCAL_INFO => {
                        let size = crate::abi::struct_info("BTLocalInfo")
                            .map(|info| info.size)
                            .unwrap_or(40);
                        if output == 0 || out_size < size as u32 {
                            return Ok(g::AEE_EBADPARM);
                        }
                        for offset in (0..size).step_by(4) {
                            self.cpu.mem.write_u32(output + offset, 0)?;
                        }
                        Ok(g::AEE_SUCCESS)
                    }
                    // No notification is ever queued.
                    g::AEEBT_CMD_GET_NOTIF_DATA => Ok(g::AEE_ENOSUCH),
                    // Setting the local name/security or configuring the driver is the machine's
                    // business, not a title's; refusing is the read-only answer.
                    g::AEEBT_CMD_SET_LOCAL_NAME
                    | g::AEEBT_CMD_SET_LOCAL_SECURITY
                    | g::AEEBT_CMD_CONFIG_APPLICATION => Ok(g::AEE_EUNSUPPORTED),
                    _ => Ok(g::AEE_EUNSUPPORTED),
                }
            }
            // `GetObject` hands out the device database and the profile objects; none is served
            // yet, and the slot is cleared before the refusal the way every `CreateInstance` does.
            "GetObject" => {
                let [class, _input, _size, out] = self.args::<4>()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                if class == g::AEEIID_BT_SPP_SERVER {
                    let addr = self.hle.new_object(
                        &mut self.cpu.mem,
                        "IBTSPPServer",
                        g::AEECLSID_BT,
                        8,
                        4,
                        &[],
                    )?;
                    return Ok(self.give_object(addr, out)?);
                }
                if class == g::AEEIID_BT_SPP_CLIENT {
                    let addr = self.hle.new_object(
                        &mut self.cpu.mem,
                        "IBTSPPClient",
                        g::AEECLSID_BT,
                        8,
                        4,
                        &[],
                    )?;
                    self.spp.insert(addr, SppState::default());
                    return Ok(self.give_object(addr, out)?);
                }
                // Both the 4.0.2 and the BREW MP headers document the manager as
                // `IBT_GetObject(po, AEECLSID_BTMgr, NULL, 0, ppMgr)` rather than through
                // `ISHELL_CreateInstance`, so a pack that follows the header asks here.
                if class == g::AEEIID_BT_DEV_DB {
                    let addr = self.hle.new_object(
                        &mut self.cpu.mem,
                        "IBTDevDB",
                        g::AEECLSID_BT,
                        8,
                        4,
                        &[],
                    )?;
                    self.devdb_cursor.insert(addr, 0);
                    return Ok(self.give_object(addr, out)?);
                }
                if class == g::AEECLSID_BTMgr {
                    let addr = self.hle.new_object(
                        &mut self.cpu.mem,
                        "IBTMgr",
                        g::AEECLSID_BTMgr,
                        8,
                        4,
                        &[],
                    )?;
                    return Ok(self.give_object(addr, out)?);
                }
                self.cpu.mem.write_u32(out, 0)?;
                Ok(g::AEE_EUNSUPPORTED)
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }
}

/// `IBTSPPServer`: the listening half of the serial port profile. A server has to publish an SPP
/// record and accept RFCOMM connections, neither of which this host does, so the object exists and
/// reports its closed state while the operations that would need a listener say so.
impl super::Runtime {
    pub(crate) fn ibt_spp_server(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEEIID_BT_SPP_SERVER])?)
            }
            "GetStatus" => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let size = crate::abi::struct_info("BTSPPStatus")
                    .map(|info| info.size)
                    .unwrap_or(20);
                for offset in (0..size).step_by(4) {
                    self.cpu.mem.write_u32(out + offset, 0)?;
                }
                let state_at = crate::abi::offset_of("BTSPPStatus", "state").expect("table");
                self.cpu
                    .mem
                    .write_u8(out + state_at, g::AEEBTSPP_ST_CLOSED as u8)?;
                Ok(g::AEE_SUCCESS)
            }
            "GetModemStatus" | "GetLineError" => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let size = crate::abi::struct_info(if name == "GetModemStatus" {
                    "BTSPPModemStatus"
                } else {
                    "BTSPPLineError"
                })
                .map(|info| info.size)
                .unwrap_or(20);
                for offset in (0..size).step_by(4) {
                    self.cpu.mem.write_u32(out + offset, 0)?;
                }
                Ok(g::AEE_SUCCESS)
            }
            "Configure" => {
                let [config, result] = self.args()?;
                if config == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                if result != 0 {
                    self.cpu.mem.write_u32(result, 0)?;
                }
                Ok(g::AEE_SUCCESS)
            }
            "Close" => Ok(g::AEE_SUCCESS),
            "Read" | "Write" => Ok(0),
            "Readable" | "Writeable" => Ok(0),
            // A listener would need a published record and an accept loop; refusing keeps the
            // caller from waiting on a port that never opens.
            "Open" | "EnableService" | "DisableService" | "OnConnRequest" | "Authorize"
            | "OnStatusChange" | "OnModemStatusChange" | "OnLineError" | "IOCtl" | "IOCtlEx"
            | "Disconnect" => Ok(g::AEE_EUNSUPPORTED),
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }
}

/// The Brew MP generation: a class factory that hands out `IBTMgr1`, `IBTRadio` and
/// `IBTDiscoverer` by IID, and profile objects by IID. The state questions answer from the host;
/// the setters and the discovery are refused, because the machine's adapter is not ours to
/// reconfigure and this host cannot scan.
impl super::Runtime {
    pub(crate) fn ibt_class_factory(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEEIID_IBTClassFactory])?)
            }
            "GetInterface" => {
                let [iid, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let object = match iid {
                    x if x == g::AEEIID_IBTMgr1 => "IBTMgr1",
                    x if x == g::AEEIID_IBTRadio => "IBTRadio",
                    x if x == g::AEEIID_IBTDiscoverer => "IBTDiscoverer",
                    _ => {
                        self.cpu.mem.write_u32(out, 0)?;
                        return Ok(g::AEE_EUNSUPPORTED);
                    }
                };
                let addr = self.hle.new_object(
                    &mut self.cpu.mem,
                    object,
                    g::AEECLSID_BTClassFactory,
                    8,
                    4,
                    &[],
                )?;
                Ok(self.give_object(addr, out)?)
            }
            // The SPP client is the one profile object this host can back with a stream.
            "GetProfile" => {
                let [iid, _params, out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                if iid == g::AEEIID_BT_SPP_SERVER {
                    let addr = self.hle.new_object(
                        &mut self.cpu.mem,
                        "IBTSPPServer",
                        g::AEECLSID_BTClassFactory,
                        8,
                        4,
                        &[],
                    )?;
                    return Ok(self.give_object(addr, out)?);
                }
                if iid == g::AEEIID_BT_SPP_CLIENT {
                    let addr = self.hle.new_object(
                        &mut self.cpu.mem,
                        "IBTSPPClient",
                        g::AEECLSID_BTClassFactory,
                        8,
                        4,
                        &[],
                    )?;
                    self.spp.insert(addr, SppState::default());
                    return Ok(self.give_object(addr, out)?);
                }
                self.cpu.mem.write_u32(out, 0)?;
                Ok(g::AEE_EUNSUPPORTED)
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }

    pub(crate) fn ibt_radio(&mut self, id: u32, this: u32, label: &str, name: &str) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEEIID_IBTRadio])?)
            }
            "RetrieveState" => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(out, self.radio.bt_radio())?;
                Ok(g::AEE_SUCCESS)
            }
            // Switching the host's radio is the machine's business, not a title's.
            "OnStateChangeNotify" | "Enable" | "Disable" => Ok(g::AEE_EUNSUPPORTED),
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }

    pub(crate) fn ibt_mgr1(&mut self, id: u32, this: u32, label: &str, name: &str) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEEIID_IBTMgr1])?)
            }
            "RetrieveState" => {
                let [state, result] = self.args()?;
                if state == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.cpu.mem.write_u32(state, self.radio.bt_radio())?;
                if result != 0 {
                    self.cpu.mem.write_u32(result, g::AEEBT_RESULT_SUCCESS)?;
                }
                Ok(g::AEE_SUCCESS)
            }
            "OnStateChangeNotify" | "EnableBT" | "DisableBT" | "SetName" | "SetShortName"
            | "SetCoD" | "SetPrefConnRole" | "SetRoleSwitchPolicy" | "SetDiscoverableMode"
            | "SetEIRData" | "SetConnectable" | "SetBlackList" | "SetWhiteList"
            | "EnableServices" | "TunePerformance" | "TuneAudioPerformance" | "Configure" => {
                Ok(g::AEE_EUNSUPPORTED)
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }

    pub(crate) fn ibt_discoverer(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEEIID_IBTDiscoverer])?)
            }
            // No event is queued: the host cannot scan.
            "GetEvent" => Ok(g::AEE_ENOSUCH),
            "OnEventNotify" | "SetDiscoveryFilter" | "StartDeviceSearch" | "CancelDeviceSearch"
            | "StartRemoteNameReq" | "CancelRemoteNameReq" | "RetrieveRemoteName" => {
                Ok(g::AEE_EUNSUPPORTED)
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }
}

/// `IBTDevDB`: the device database. It is the 4.0.2/MP way to walk the devices the machine knows,
/// so the enumeration answers from the same snapshot the manager reports; writes go to the machine's
/// own store and are refused here rather than half-applied.
impl super::Runtime {
    pub(crate) fn ibt_devdb(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEEIID_BT_DEV_DB])?)
            }
            "EnumInit" => {
                let [_filter] = self.args()?;
                // The filter word is a `BTDevDBEnumerator`; honoring every field would mean
                // reproducing the search predicate, and this host has no filterable index. The
                // enumeration starts at the beginning and the caller filters what it reads.
                self.devdb_cursor.insert(this, 0);
                Ok(g::AEEBT_RESULT_SUCCESS)
            }
            "EnumNext" => {
                let [entry] = self.args()?;
                if entry == 0 {
                    return Ok(g::AEEBT_RESULT_BAD_PARAM);
                }
                let devices = self.radio.bt_devices();
                let cursor = *self.devdb_cursor.get(&this).unwrap_or(&0) as usize;
                if cursor >= devices.len() {
                    return Ok(g::AEEBT_RESULT_ENTRY_NOT_FOUND);
                }
                let device = devices[cursor].clone();
                self.write_devdb_entry(entry, &device)?;
                self.devdb_cursor.insert(this, cursor as u32 + 1);
                Ok(g::AEEBT_RESULT_SUCCESS)
            }
            "Read" => {
                let [entry] = self.args()?;
                if entry == 0 {
                    return Ok(g::AEEBT_RESULT_BAD_PARAM);
                }
                // `BTDBEntry` starts with the flags and carries `BTDeviceInfo.bdAddr` at +16; the
                // caller fills the address and asks for the rest.
                let address = self.cpu.mem.read_bytes(entry + 16, 6)?;
                let found = self
                    .radio
                    .bt_devices()
                    .into_iter()
                    .find(|device| device.address[..] == address[..]);
                match found {
                    Some(device) => {
                        self.write_devdb_entry(entry, &device)?;
                        Ok(g::AEEBT_RESULT_SUCCESS)
                    }
                    None => Ok(g::AEEBT_RESULT_ENTRY_NOT_FOUND),
                }
            }
            // The database belongs to the machine's pairing store; a title writes through the
            // manager/UI, not here.
            "Add" | "Update" | "Bond" => Ok(g::AEE_EUNSUPPORTED),
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }

    /// Fill a `BTDBEntry` from one host device: the two flags, then `BTDeviceInfo` with the address
    /// and the class of device. Everything this host does not know stays zero.
    fn write_devdb_entry(&mut self, at: u32, device: &BtDevice) -> HResult<()> {
        let size = crate::abi::struct_info("BTDBEntry")
            .map(|info| info.size)
            .unwrap_or(52);
        for offset in (0..size).step_by(4) {
            self.cpu.mem.write_u32(at + offset, 0)?;
        }
        let bonded = crate::abi::offset_of("BTDBEntry", "bBonded").expect("in the tables");
        let connected = crate::abi::offset_of("BTDBEntry", "bConnected").expect("in the tables");
        self.cpu.mem.write_u8(at + bonded, device.paired as u8)?;
        self.cpu.mem.write_u8(at + connected, device.connected as u8)?;
        let info = crate::abi::offset_of("BTDBEntry", "deviceInfo").expect("in the tables");
        for (index, byte) in device.address.iter().enumerate() {
            self.cpu.mem.write_u8(at + info + index as u32, *byte)?;
        }
        let cod = crate::abi::offset_of("BTDeviceInfo", "COD").expect("in the tables");
        let word = device.class_of_device;
        self.cpu.mem.write_u8(at + info + cod, (word & 0xff) as u8)?;
        self.cpu
            .mem
            .write_u8(at + info + cod + 1, ((word >> 8) & 0xff) as u8)?;
        self.cpu
            .mem
            .write_u8(at + info + cod + 2, ((word >> 16) & 0xff) as u8)?;
        Ok(())
    }
}

/// The 2.x/3.1.2 Bluetooth set: `IBTSIOPort` (serial port over RFCOMM), `IBTSDP` (service
/// discovery) and `IBTAG` (audio gateway). None of them shares a slot with the 4.0.2 family; they
/// are served so an old pack's `ISHELL_CreateInstance` finds the object it names, and every method
/// this host cannot honour says so instead of inventing a connection.
impl super::Runtime {
    pub(crate) fn ibtsioport(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> Result<u32, super::Error> {
        let mut state = self.old_spp.get(&this).cloned().unwrap_or_default();
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEECLSID_BTSIOPORT])?)
            }
            "Open" => {
                let [info] = self.args()?;
                if info == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let master_at = crate::abi::offset_of("AEEBTConnectionInfo", "bMaster").expect("table");
                let address_at = crate::abi::offset_of("AEEBTConnectionInfo", "bdAddr").expect("table");
                let channel_at =
                    crate::abi::offset_of("AEEBTConnectionInfo", "btServerChannel").expect("table");
                // Slave (listening) mode needs a published SPP record, which this host does not
                // create; only the master side has a stream to open.
                if self.cpu.mem.read_u8(info + master_at)? == 0 {
                    return Ok(g::AEE_EUNSUPPORTED);
                }
                let bytes = self.cpu.mem.read_bytes(info + address_at, 6)?;
                let mut address = [0u8; 6];
                address.copy_from_slice(&bytes[..6]);
                let channel = self.cpu.mem.read_u8(info + channel_at)? as u32;
                if state.link != 0 {
                    self.radio.spp_close(state.link);
                    state.link = 0;
                }
                match self.radio.spp_open(address, channel) {
                    Some(link) => {
                        state.link = link;
                        state.state = g::AEEBT_ST_CONNECTED;
                        state.error = 0;
                    }
                    None => {
                        state.state = g::AEEBT_ST_CLOSED;
                        state.error = g::AEE_EFAILED as i32;
                    }
                }
                let opened = state.link != 0;
                self.old_spp.insert(this, state);
                Ok(if opened { g::AEE_SUCCESS } else { g::AEE_EFAILED })
            }
            "Read" => {
                let [buffer, length] = self.args()?;
                if state.link == 0 || buffer == 0 || length == 0 {
                    return Ok(0);
                }
                let want = (length as usize).min(4096);
                let mut data = vec![0u8; want];
                let got = self.radio.spp_read(state.link, &mut data).min(want);
                self.cpu.mem.write_bytes(buffer, &data[..got])?;
                Ok(got as u32)
            }
            "Write" => {
                let [buffer, length] = self.args()?;
                if state.link == 0 || buffer == 0 || length == 0 {
                    return Ok(0);
                }
                let want = (length as usize).min(4096);
                let data = self.cpu.mem.read_bytes(buffer, want)?;
                let sent = self.radio.spp_write(state.link, &data).min(want);
                Ok(sent as u32)
            }
            "GetState" => Ok(state.state),
            "GetLastError" => Ok(state.error as u32),
            // The callback is the pack's "tell me later"; with no asynchronous pump the stream is
            // ready as soon as it is open, so it is resumed at once.
            "Readable" | "Writeable" => {
                let [callback] = self.args()?;
                if state.link != 0 && callback != 0 {
                    self.dispatcher_resume(callback, false)?;
                }
                Ok(0)
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }
            .into()),
        }
    }

    pub(crate) fn ibtsdp(&mut self, id: u32, this: u32, label: &str, name: &str) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEECLSID_BTSDP])?)
            }
            // Service discovery needs a radio scan and a result-list layout this host does not
            // have; the caller gets the documented error rather than an empty "success".
            "DiscoverDevices" | "GetRemoteServerChannel" | "GetDeviceName" => {
                Ok(g::AEE_EUNSUPPORTED)
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }

    pub(crate) fn ibtag(&mut self, id: u32, this: u32, label: &str, name: &str) -> HResult<u32> {
        match name {
            "Open" | "SendCommand" | "GetEvent" | "GetLastError" => Ok(g::AEE_EUNSUPPORTED),
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }
}

/// `IBTSPPClient`: the serial-port profile client. The header's state machine is kept here; the
/// bytes go through the radio host, which is the only side that can open an RFCOMM stream.
impl super::Runtime {
    pub(crate) fn ibt_spp_client(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> Result<u32, super::Error> {
        let Some(mut state) = self.spp.get(&this).cloned() else {
            return Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }
            .into());
        };
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEEIID_BT_SPP_CLIENT, g::AEEIID_BTSPP])?)
            }
            "GetStatus" => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let info = crate::abi::struct_info("BTSPPStatus");
                let size = info.map(|info| info.size).unwrap_or(20);
                for offset in (0..size).step_by(4) {
                    self.cpu.mem.write_u32(out + offset, 0)?;
                }
                for (index, byte) in state.address.iter().enumerate() {
                    self.cpu.mem.write_u8(out + index as u32, *byte)?;
                }
                let stream_at = crate::abi::offset_of("BTSPPStatus", "streamID").expect("table");
                let state_at = crate::abi::offset_of("BTSPPStatus", "state").expect("table");
                let result_at = crate::abi::offset_of("BTSPPStatus", "result").expect("table");
                let channel_at = crate::abi::offset_of("BTSPPStatus", "uChannel").expect("table");
                self.cpu
                    .mem
                    .write_u16(out + stream_at, state.link & 0xffff)?;
                self.cpu.mem.write_u8(out + state_at, state.state as u8)?;
                self.cpu
                    .mem
                    .write_u32(out + result_at, state.result as u32)?;
                self.cpu.mem.write_u32(out + channel_at, state.channel)?;
                Ok(g::AEE_SUCCESS)
            }
            "GetModemStatus" => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                // No bytes have been lost and no modem lines exist over an emulated stream, so the
                // bitmap is zero — the true answer, not an invented one.
                let size = crate::abi::struct_info("BTSPPModemStatus")
                    .map(|info| info.size)
                    .unwrap_or(8);
                for offset in (0..size).step_by(4) {
                    self.cpu.mem.write_u32(out + offset, 0)?;
                }
                let stream_at =
                    crate::abi::offset_of("BTSPPModemStatus", "streamID").expect("table");
                self.cpu
                    .mem
                    .write_u16(out + stream_at, state.link & 0xffff)?;
                Ok(g::AEE_SUCCESS)
            }
            "GetLineError" => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let size = crate::abi::struct_info("BTSPPLineError")
                    .map(|info| info.size)
                    .unwrap_or(20);
                for offset in (0..size).step_by(4) {
                    self.cpu.mem.write_u32(out + offset, 0)?;
                }
                let stream_at =
                    crate::abi::offset_of("BTSPPLineError", "streamID").expect("table");
                self.cpu
                    .mem
                    .write_u16(out + stream_at, state.link & 0xffff)?;
                Ok(g::AEE_SUCCESS)
            }
            "Configure" => {
                let [config, result, callback] = self.args()?;
                if config == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let size = crate::abi::struct_info("BTSPPConfig")
                    .map(|info| info.size)
                    .unwrap_or(5)
                    .min(8);
                let bytes = self.cpu.mem.read_bytes(config, size as usize)?;
                state.config[..bytes.len()].copy_from_slice(&bytes);
                state.result = 0;
                self.spp.insert(this, state);
                if result != 0 {
                    self.cpu.mem.write_u32(result, 0)?;
                }
                if callback != 0 {
                    self.dispatcher_resume(callback, false)?;
                }
                Ok(g::AEE_SUCCESS)
            }
            "Connect" => {
                let [address, channel, result, callback] = self.args()?;
                if address == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let bytes = self.cpu.mem.read_bytes(address, 6)?;
                state.address.copy_from_slice(&bytes[..6]);
                state.channel = channel;
                match self.radio.spp_open(state.address, channel) {
                    Some(link) => {
                        state.link = link;
                        state.state = g::AEEBTSPP_ST_CONNECTED;
                        state.result = 0;
                    }
                    None => {
                        state.link = 0;
                        state.state = g::AEEBTSPP_ST_OPEN_ERROR;
                        state.result = 1;
                    }
                }
                let result_code = state.result;
                self.spp.insert(this, state);
                if result != 0 {
                    self.cpu.mem.write_u32(result, result_code as u32)?;
                }
                if callback != 0 {
                    self.dispatcher_resume(callback, false)?;
                }
                Ok(g::AEE_SUCCESS)
            }
            "Disconnect" => {
                let [result, callback] = self.args()?;
                if state.link != 0 {
                    self.radio.spp_close(state.link);
                }
                state.link = 0;
                state.state = g::AEEBTSPP_ST_DISCONNECTED;
                state.result = 0;
                self.spp.insert(this, state);
                if result != 0 {
                    self.cpu.mem.write_u32(result, 0)?;
                }
                if callback != 0 {
                    self.dispatcher_resume(callback, false)?;
                }
                Ok(g::AEE_SUCCESS)
            }
            "Read" => {
                let [buffer, length] = self.args()?;
                if state.state != g::AEEBTSPP_ST_CONNECTED || buffer == 0 || length == 0 {
                    return Ok(0);
                }
                let want = (length as usize).min(4096);
                let mut data = vec![0u8; want];
                let got = self.radio.spp_read(state.link, &mut data);
                let got = got.min(want);
                self.cpu.mem.write_bytes(buffer, &data[..got])?;
                Ok(got as u32)
            }
            "Write" => {
                let [buffer, length] = self.args()?;
                if state.state != g::AEEBTSPP_ST_CONNECTED || buffer == 0 || length == 0 {
                    return Ok(0);
                }
                let want = (length as usize).min(4096);
                let data = self.cpu.mem.read_bytes(buffer, want)?;
                let sent = self.radio.spp_write(state.link, &data);
                Ok(sent.min(want) as u32)
            }
            // A stream with nothing to say yet: the callback is the pack's request to be told later,
            // and this host has no asynchronous pump to wake it with.
            "Readable" | "Writeable" => {
                let [_callback] = self.args()?;
                Ok(0)
            }
            "GetLastError" => Ok(0),
            "Open" => Ok(g::AEE_SUCCESS),
            "Close" => {
                if state.link != 0 {
                    self.radio.spp_close(state.link);
                }
                state.link = 0;
                state.state = g::AEEBTSPP_ST_CLOSED;
                self.spp.insert(this, state);
                Ok(g::AEE_SUCCESS)
            }
            "OnStatusChange" | "OnModemStatusChange" | "OnLineError" => Ok(g::AEE_EUNSUPPORTED),
            "IOCtl" | "IOCtlEx" => Ok(g::AEE_EUNSUPPORTED),
            // No service discovery is wired to the host yet: the enumeration is well-formed and
            // empty rather than refused, which is what a phone with the profile switched off says.
            "FindServersInit" => Ok(g::AEE_SUCCESS),
            "FindServersNext" | "GetServerInfo" => Ok(g::AEE_ENOSUCH),
            "CancelServerSearch" => {
                let [callback] = self.args()?;
                if callback != 0 {
                    self.dispatcher_resume(callback, false)?;
                }
                Ok(g::AEE_SUCCESS)
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }
            .into()),
        }
    }
}

/// `IBTMgr`: the adapter's state and its local settings. The command channel (`IBT`) and the
/// profiles (`IBTSPP`, `IBTA2DP`) are separate objects; this one is the manager a title creates
/// first, and answering it is what tells the title whether the machine has a radio at all.
impl super::Runtime {
    pub(crate) fn ibtmgr(
        &mut self,
        id: u32,
        this: u32,
        label: &str,
        name: &str,
    ) -> HResult<u32> {
        match name {
            "QueryInterface" => {
                let [iid, ppv] = self.args()?;
                Ok(self.answer_qi(this, iid, ppv, &[g::AEEIID_IBTMgr])?)
            }
            "GetRadioState" => {
                let [out] = self.args()?;
                if out == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                let state = self.radio.bt_radio();
                self.cpu.mem.write_u32(out, state)?;
                Ok(g::AEE_SUCCESS)
            }
            "GetLocalSettings" => {
                let [bitmap, settings] = self.args()?;
                let _ = bitmap;
                if settings == 0 {
                    return Ok(g::AEE_EBADPARM);
                }
                self.write_bt_local_settings(settings)?;
                Ok(g::AEE_SUCCESS)
            }
            // No event is ever queued: the host has no notifier wiring, and an answer that named a
            // made-up event would be worse than "there is none".
            "GetEvent" => Ok(g::AEE_ENOSUCH),
            // Read-only machine: the setters refuse rather than pretending the adapter changed.
            "OnEventNotify" | "SetName" | "SetCoD" | "SetSecurity" | "SetPrefConnRole"
            | "SetRoleSwitchPolicy" | "SetBlockedDevList" | "SetSvcSecurity" | "OnConnRequest"
            | "GetConnRequest" | "AuthorizeConnReq" | "TuneScanPerformance" | "DisableRadio"
            | "EnableRadio" | "DisableVisibility" | "RestoreVisibility" => {
                Ok(g::AEE_EUNSUPPORTED)
            }
            _ => Err(HleError::Unimplemented {
                id,
                label: label.to_string(),
                this,
            }),
        }
    }

    /// `BTLocalSettings`, filled from what the platform knows. The address and the CoD are the
    /// manager's to answer; this host leaves them zero rather than inventing an adapter identity.
    fn write_bt_local_settings(&mut self, at: u32) -> HResult<()> {
        let info = crate::abi::struct_info("BTLocalSettings");
        let size = info.map(|info| info.size).unwrap_or(80);
        for offset in (0..size).step_by(4) {
            self.cpu.mem.write_u32(at + offset, 0)?;
        }
        let name_at = crate::abi::offset_of("BTLocalSettings", "u8Name").expect("in the tables");
        let name = self.radio.bt_name();
        // `u8Name` is a fixed 30-byte field the header does not NUL-guarantee; write at most 29
        // bytes and a terminator, and leave the rest zero.
        let bytes = name.as_bytes();
        let count = bytes.len().min(29);
        for (index, byte) in bytes[..count].iter().enumerate() {
            self.cpu.mem.write_u8(at + name_at + index as u32, *byte)?;
        }
        self.cpu.mem.write_u8(at + name_at + count as u32, 0)?;
        Ok(())
    }
}

/// The longest AECHAR string the store will read for one option. The header's longest (a 128-bit
/// WEP key) is 26 characters; a profile name is shorter than this bound by a wide margin, and a
/// string with no terminator in sight is a corrupt record, not a long one.
const MAX_TEXT: usize = 1024;

/// What the platform says about its radios.
///
/// A manager implements this over the machine's real WLAN service; the HLE asks it for profiles,
/// stores edits back, and reports the counters. A run with no manager gets [`NoRadio`].
pub trait RadioHost: Send {
    /// The profile ids the store holds, in the order the header's enumeration should hand them out.
    fn wifi_profiles(&self) -> Vec<u32> {
        Vec::new()
    }

    /// The options stored under one id. `None` is `ENOSUCH`: no profile with that id.
    fn wifi_load(&self, _id: u32) -> Option<WifiOptions> {
        None
    }

    /// Store a profile. `false` when this platform cannot write (a run with no radio manager).
    fn wifi_commit(&mut self, _id: u32, _options: &WifiOptions) -> bool {
        false
    }

    /// `(tx_bytes, rx_bytes)` for `IWIFI::GetStatistics`.
    fn wifi_statistics(&self) -> (u32, u32) {
        (0, 0)
    }

    /// The `AEEBT_RADIO_*` bits for `IBTMgr::GetRadioState`. Zero is "no radio at all", which is
    /// distinct from a radio that is present but switched off ([`AEEBT_RADIO_OFF`](crate::abi::generated::AEEBT_RADIO_OFF)).
    fn bt_radio(&self) -> u32 {
        0
    }

    /// The local adapter's name, as `BTLocalSettings::u8Name` carries it.
    fn bt_name(&self) -> String {
        String::new()
    }

    /// The devices the machine knows about — paired ones at least.
    fn bt_devices(&self) -> Vec<BtDevice> {
        Vec::new()
    }

    /// Whether guest networking should stay on the machine's own loopback. The manager answers from
    /// the wireless mode; the core only asks.
    fn internal_network(&self) -> bool {
        false
    }

    /// Open an RFCOMM stream to `address` on `channel` (the SPP server channel). `Some(handle)` is a
    /// live stream; `None` is "the machine cannot connect", which is also what a platform with no
    /// SPP bridge answers.
    fn spp_open(&mut self, _address: [u8; 6], _channel: u32) -> Option<u32> {
        None
    }

    /// Up to `buf.len()` bytes from the stream; zero when nothing arrived.
    fn spp_read(&mut self, _handle: u32, _buf: &mut [u8]) -> usize {
        0
    }

    /// Write bytes to the stream; the number accepted.
    fn spp_write(&mut self, _handle: u32, _data: &[u8]) -> usize {
        0
    }

    fn spp_close(&mut self, _handle: u32) {}
}

/// One option across the C seam: `kind` 0 carries `word`, `kind` 1 carries a NUL-terminated UTF-16
/// string in `text`. The shape is the manager's to fill; the ranges are [`is_u32_opt`] and
/// [`is_text_opt`].
#[repr(C)]
pub struct QuoinWifiOpt {
    pub id: i32,
    pub kind: u32,
    pub word: u32,
    pub text: *const u16,
}

/// One Bluetooth device across the C seam. `name` is NUL-terminated UTF-16 owned by the manager,
/// valid until the next `bt_devices` call.
#[repr(C)]
pub struct QuoinBtDevice {
    pub address: [u8; 6],
    pub class_of_device: u32,
    pub paired: u32,
    pub connected: u32,
    pub name: *const u16,
}

/// The host radio a manager hands the core: a context pointer and four callbacks.
///
/// Every platform adapts through this one struct — the Windows WLAN API, CoreWLAN, nl80211 — and
/// the core never learns which one answered. A null `wifi_load` (or a null struct) is the "no
/// radio" machine, which is the same answer [`NoRadio`] gives.
#[repr(C)]
pub struct QuoinRadioHost {
    pub ctx: *mut core::ffi::c_void,
    /// Fill up to `cap` ids; returns the number of profiles (a count larger than `cap` means the
    /// caller should ask again with a bigger buffer).
    pub wifi_profiles: Option<unsafe extern "C" fn(*mut core::ffi::c_void, *mut u32, usize) -> usize>,
    /// Fill up to `cap` options for one profile; returns the number of options, as above.
    pub wifi_load:
        Option<unsafe extern "C" fn(*mut core::ffi::c_void, u32, *mut QuoinWifiOpt, usize) -> usize>,
    /// Store a profile. Non-zero is success. `options` is the manager's own array to read.
    pub wifi_commit: Option<
        unsafe extern "C" fn(*mut core::ffi::c_void, u32, *const QuoinWifiOpt, usize) -> u32,
    >,
    /// `(tx, rx)` byte counters for `IWIFI::GetStatistics`.
    pub wifi_statistics: Option<unsafe extern "C" fn(*mut core::ffi::c_void, *mut u32, *mut u32)>,
    /// The `AEEBT_RADIO_*` bits; zero is "this machine has no Bluetooth radio".
    pub bt_radio_state: Option<unsafe extern "C" fn(*mut core::ffi::c_void) -> u32>,
    /// The local adapter's name as NUL-terminated UTF-16, owned by the manager.
    pub bt_name: Option<unsafe extern "C" fn(*mut core::ffi::c_void) -> *const u16>,
    /// Fill up to `cap` devices; returns the number the manager has, as the two-phase convention
    /// `wifi_profiles` uses.
    pub bt_devices: Option<
        unsafe extern "C" fn(*mut core::ffi::c_void, *mut QuoinBtDevice, usize) -> usize,
    >,
    /// Non-zero when the manager's wireless mode is "internal".
    pub internal_network: Option<unsafe extern "C" fn(*mut core::ffi::c_void) -> u32>,
    /// Open an SPP stream: non-zero and a handle in `*link` on success.
    pub spp_open:
        Option<unsafe extern "C" fn(*mut core::ffi::c_void, *const u8, u32, *mut u32) -> u32>,
    /// Read up to `cap` bytes; the count read, or a negative error.
    pub spp_read:
        Option<unsafe extern "C" fn(*mut core::ffi::c_void, u32, *mut u8, u32) -> i32>,
    /// Send bytes; the count accepted, or a negative error.
    pub spp_write:
        Option<unsafe extern "C" fn(*mut core::ffi::c_void, u32, *const u8, u32) -> i32>,
    pub spp_close: Option<unsafe extern "C" fn(*mut core::ffi::c_void, u32)>,
}

/// The [`RadioHost`] a [`QuoinRadioHost`] becomes.
pub struct CRadio {
    host: QuoinRadioHost,
}

// The struct is the manager's: it is handed over once, used from the guest's thread, and the
// manager keeps its own context alive for the length of the session. The raw pointers are the ABI,
// not shared Rust state.
unsafe impl Send for CRadio {}

impl CRadio {
    pub fn new(host: QuoinRadioHost) -> Self {
        Self { host }
    }
}

impl RadioHost for CRadio {
    fn wifi_profiles(&self) -> Vec<u32> {
        let Some(call) = self.host.wifi_profiles else {
            return Vec::new();
        };
        let ctx = self.host.ctx;
        // SAFETY: the manager's callback owns the buffer it fills, and is asked for the count with a
        // null buffer first.
        unsafe {
            let count = call(ctx, std::ptr::null_mut(), 0);
            if count == 0 {
                return Vec::new();
            }
            let mut ids = vec![0u32; count];
            let filled = call(ctx, ids.as_mut_ptr(), count);
            ids.truncate(filled.min(count));
            ids
        }
    }

    fn wifi_load(&self, id: u32) -> Option<WifiOptions> {
        let call = self.host.wifi_load?;
        let ctx = self.host.ctx;
        // SAFETY: as above; the manager fills `QuoinWifiOpt` values whose `text` points at its own
        // storage, and the values are copied out before the call returns.
        unsafe {
            let count = call(ctx, id, std::ptr::null_mut(), 0);
            if count == 0 {
                return Some(WifiOptions::default());
            }
            let mut raw: Vec<QuoinWifiOpt> = (0..count)
                .map(|_| QuoinWifiOpt {
                    id: 0,
                    kind: 0,
                    word: 0,
                    text: std::ptr::null(),
                })
                .collect();
            let filled = call(ctx, id, raw.as_mut_ptr(), count);
            raw.truncate(filled.min(count));
            let mut options = WifiOptions::default();
            for opt in raw {
                let value = if opt.kind == 1 {
                    let text = read_c_text(opt.text);
                    WifiValue::Text(text)
                } else {
                    WifiValue::U32(opt.word)
                };
                options.set(opt.id, value);
            }
            Some(options)
        }
    }

    fn wifi_commit(&mut self, id: u32, options: &WifiOptions) -> bool {
        let Some(call) = self.host.wifi_commit else {
            return false;
        };
        let ctx = self.host.ctx;
        // The strings have to outlive the call, so they are built first and the struct points into
        // them while the manager reads.
        let mut owned: Vec<Vec<u16>> = Vec::new();
        let mut raw: Vec<QuoinWifiOpt> = Vec::new();
        for (opt_id, value) in options.iter() {
            match value {
                WifiValue::U32(word) => raw.push(QuoinWifiOpt {
                    id: *opt_id,
                    kind: 0,
                    word: *word,
                    text: std::ptr::null(),
                }),
                WifiValue::Text(text) => {
                    let mut units: Vec<u16> = text.encode_utf16().collect();
                    units.push(0);
                    owned.push(units);
                }
            }
        }
        // Second pass: point the text entries at the owned buffers now that the vector will not move
        // again. `owned` is not touched after this, so the pointers stay valid for the call.
        let mut text_index = 0;
        for (opt_id, value) in options.iter() {
            if let WifiValue::Text(_) = value {
                raw.push(QuoinWifiOpt {
                    id: *opt_id,
                    kind: 1,
                    word: 0,
                    text: owned[text_index].as_ptr(),
                });
                text_index += 1;
            }
        }
        // SAFETY: the manager's callback reads the array it is given and copies what it keeps.
        let answer = unsafe { call(ctx, id, raw.as_ptr(), raw.len()) };
        answer != 0
    }

    fn wifi_statistics(&self) -> (u32, u32) {
        let Some(call) = self.host.wifi_statistics else {
            return (0, 0);
        };
        let ctx = self.host.ctx;
        let mut tx = 0u32;
        let mut rx = 0u32;
        // SAFETY: the manager writes two words into storage that outlives the call.
        unsafe { call(ctx, &mut tx, &mut rx) };
        (tx, rx)
    }

    fn bt_radio(&self) -> u32 {
        let Some(call) = self.host.bt_radio_state else {
            return 0;
        };
        let ctx = self.host.ctx;
        // SAFETY: the callback is handed the manager's own context and answers a word.
        unsafe { call(ctx) }
    }

    fn bt_name(&self) -> String {
        let Some(call) = self.host.bt_name else {
            return String::new();
        };
        let ctx = self.host.ctx;
        // SAFETY: the manager owns the string it returns for the caller to read now.
        let ptr = unsafe { call(ctx) };
        read_c_text(ptr)
    }

    fn bt_devices(&self) -> Vec<BtDevice> {
        let Some(call) = self.host.bt_devices else {
            return Vec::new();
        };
        let ctx = self.host.ctx;
        // SAFETY: the two-phase call and the string lifetime are the same contract `wifi_load`
        // documents.
        unsafe {
            let count = call(ctx, std::ptr::null_mut(), 0);
            if count == 0 {
                return Vec::new();
            }
            let mut raw: Vec<QuoinBtDevice> = (0..count)
                .map(|_| QuoinBtDevice {
                    address: [0; 6],
                    class_of_device: 0,
                    paired: 0,
                    connected: 0,
                    name: std::ptr::null(),
                })
                .collect();
            let filled = call(ctx, raw.as_mut_ptr(), count);
            raw.truncate(filled.min(count));
            raw.into_iter()
                .map(|device| BtDevice {
                    address: device.address,
                    name: read_c_text(device.name),
                    class_of_device: device.class_of_device,
                    paired: device.paired != 0,
                    connected: device.connected != 0,
                })
                .collect()
        }
    }

    fn internal_network(&self) -> bool {
        let Some(call) = self.host.internal_network else {
            return false;
        };
        let ctx = self.host.ctx;
        // SAFETY: the callback reads the manager's own mode and answers a word.
        unsafe { call(ctx) != 0 }
    }

    fn spp_open(&mut self, address: [u8; 6], channel: u32) -> Option<u32> {
        let call = self.host.spp_open?;
        let ctx = self.host.ctx;
        let mut link = 0u32;
        // SAFETY: the manager reads the six bytes and writes the handle it opened.
        let ok = unsafe { call(ctx, address.as_ptr(), channel, &mut link) };
        (ok != 0 && link != 0).then_some(link)
    }

    fn spp_read(&mut self, handle: u32, buf: &mut [u8]) -> usize {
        let Some(call) = self.host.spp_read else {
            return 0;
        };
        let ctx = self.host.ctx;
        // SAFETY: `buf` is the manager's destination for exactly its length.
        let answer = unsafe { call(ctx, handle, buf.as_mut_ptr(), buf.len() as u32) };
        answer.max(0) as usize
    }

    fn spp_write(&mut self, handle: u32, data: &[u8]) -> usize {
        let Some(call) = self.host.spp_write else {
            return 0;
        };
        let ctx = self.host.ctx;
        // SAFETY: `data` is a readable slice for the call's duration.
        let answer = unsafe { call(ctx, handle, data.as_ptr(), data.len() as u32) };
        answer.max(0) as usize
    }

    fn spp_close(&mut self, handle: u32) {
        if let Some(call) = self.host.spp_close {
            let ctx = self.host.ctx;
            // SAFETY: the handle came from this manager's `spp_open`.
            unsafe { call(ctx, handle) };
        }
    }
}

/// Read a NUL-terminated UTF-16 string a manager handed over.
///
/// The bound is the same one the guest-side reader uses: a profile name or a key is short, and a
/// pointer with no terminator in sight is a broken manager rather than a long string.
fn read_c_text(text: *const u16) -> String {
    if text.is_null() {
        return String::new();
    }
    let mut out = String::new();
    for index in 0..MAX_TEXT {
        // SAFETY: the manager's string is NUL-terminated and owned by the manager for the call.
        let unit = unsafe { *text.add(index) };
        if unit == 0 {
            break;
        }
        out.push(char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'));
    }
    out
}

/// A machine with no WLAN radio: no profiles, no counters, and nothing to commit.
#[derive(Debug, Default)]
pub struct NoRadio;

impl RadioHost for NoRadio {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::Mem;

    #[test]
    fn the_two_option_ranges_are_what_the_header_says() {
        assert!(is_u32_opt(OPT_PROFILE_ID));
        assert!(is_u32_opt(OPT_AUTHENTICATION));
        assert!(!is_u32_opt(OPT_SSID));
        assert!(is_text_opt(OPT_SSID));
        assert!(is_text_opt(OPT_DEFAULT_GATEWAY));
        assert!(!is_text_opt(OPT_PROFILE_ID));
        // The reserved and interface ranges are not Wi-Fi options.
        assert!(!is_u32_opt(0x0001_0000));
        assert!(!is_text_opt(0x0003_1800));
    }

    #[test]
    fn a_32_bit_option_round_trips_through_guest_memory() {
        let mut mem = Mem::new();
        mem.set_heap(crate::layout::HEAP_BASE, crate::layout::HEAP_LIMIT);
        let word = mem.alloc_zeroed(4).expect("a word");
        let opt = mem.alloc_zeroed(8).expect("an option");
        mem.write_u32(opt, OPT_CHANNEL as u32).unwrap();
        mem.write_u32(opt + 4, word).unwrap();
        mem.write_u32(word, 6).unwrap();
        let (id, value) = WifiOptions::read_opt(&mem, opt).unwrap().expect("an option");
        assert_eq!(id, OPT_CHANNEL);
        assert_eq!(value, WifiValue::U32(6));

        mem.write_u32(opt, OPT_SSID as u32).unwrap();
        let mut store = WifiOptions::default();
        store.set(id, value.clone());
        WifiOptions::write_opt(&mut mem, opt, &value).unwrap();
        assert_eq!(mem.read_u32(word).unwrap(), 6);
    }

    #[test]
    fn a_string_option_is_an_aechar_pointer() {
        let mut mem = Mem::new();
        mem.set_heap(crate::layout::HEAP_BASE, crate::layout::HEAP_LIMIT);
        let text = mem.alloc_zeroed(64).expect("a buffer");
        let opt = mem.alloc_zeroed(8).expect("an option");
        let units: Vec<u16> = "Quoin".encode_utf16().chain(std::iter::once(0)).collect();
        mem.write_u16str(text, &units).unwrap();
        mem.write_u32(opt, OPT_SSID as u32).unwrap();
        mem.write_u32(opt + 4, text).unwrap();
        let (id, value) = WifiOptions::read_opt(&mem, opt).unwrap().expect("an option");
        assert_eq!(id, OPT_SSID);
        assert_eq!(value, WifiValue::Text("Quoin".into()));

        // ... and back into a second buffer.
        let out = mem.alloc_zeroed(64).expect("another buffer");
        mem.write_u32(opt + 4, out).unwrap();
        WifiOptions::write_opt(&mut mem, opt, &value).unwrap();
        let read = mem.read_u16str(out, 8).unwrap();
        let text: String = read
            .into_iter()
            .map(|unit| char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'))
            .collect();
        assert_eq!(text, "Quoin");
    }

    #[test]
    fn an_id_outside_both_ranges_is_refused_rather_than_guessed() {
        let mut mem = Mem::new();
        mem.set_heap(crate::layout::HEAP_BASE, crate::layout::HEAP_LIMIT);
        let opt = mem.alloc_zeroed(8).expect("an option");
        mem.write_u32(opt, 0x0007_0000).unwrap();
        assert!(WifiOptions::read_opt(&mem, opt).unwrap().is_none());
    }

    struct TestRadio;

    impl RadioHost for TestRadio {
        fn wifi_profiles(&self) -> Vec<u32> {
            vec![1]
        }

        fn wifi_load(&self, id: u32) -> Option<WifiOptions> {
            if id != 1 {
                return None;
            }
            let mut options = WifiOptions::default();
            options.set(OPT_SSID, WifiValue::Text("Cafe".into()));
            options.set(OPT_CHANNEL, WifiValue::U32(6));
            Some(options)
        }

        fn wifi_commit(&mut self, id: u32, _options: &WifiOptions) -> bool {
            id == 1
        }

        fn wifi_statistics(&self) -> (u32, u32) {
            (10, 20)
        }

        fn bt_radio(&self) -> u32 {
            g::AEEBT_RADIO_IDLE
        }

        fn bt_name(&self) -> String {
            "QuoinLink".into()
        }

        fn bt_devices(&self) -> Vec<BtDevice> {
            vec![BtDevice {
                address: [1, 2, 3, 4, 5, 6],
                name: "Pad".into(),
                class_of_device: 0x2504,
                paired: true,
                connected: false,
            }]
        }
    }

    /// Call one `IWIFI` slot the way the dispatcher does: `r1..` are the arguments, `this` is the
    /// object the vtable belongs to.
    fn call(rt: &mut super::super::Runtime, this: u32, name: &str, args: &[u32]) -> u32 {
        for (slot, value) in args.iter().enumerate() {
            rt.cpu.r[slot + 1] = *value;
        }
        rt.iwifi(0, this, "IWIFI", name).expect("an answer")
    }

    fn call_opts(rt: &mut super::super::Runtime, this: u32, name: &str, args: &[u32]) -> u32 {
        for (slot, value) in args.iter().enumerate() {
            rt.cpu.r[slot + 1] = *value;
        }
        rt.iwifi_opts(0, this, "IWIFIOpts", name).expect("an answer")
    }

    #[test]
    fn a_machine_with_no_radio_answers_the_shapes_the_header_names() {
        let mut rt = super::super::Runtime::new();
        let opts = rt.cpu.mem.alloc_zeroed(8).expect("an options object");
        assert_eq!(call(&mut rt, 0, "LoadOptions", &[0, opts]), g::AEE_ENOSUCH);
        assert_eq!(call(&mut rt, 0, "EnumProfileInit", &[]), g::AEE_SUCCESS);
        let out = rt.cpu.mem.alloc_zeroed(4).expect("a word");
        assert_eq!(
            call(&mut rt, 0, "EnumNextProfile", &[out]),
            g::AEE_ENOSUCH
        );
        let stats = rt.cpu.mem.alloc_zeroed(12).expect("statistics");
        assert_eq!(
            call(&mut rt, 0, "GetStatistics", &[stats]),
            g::AEE_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u32(stats).unwrap(), 12, "dwSize");
        assert_eq!(rt.cpu.mem.read_u32(stats + 4).unwrap(), 0);
        // Nothing to commit on a machine with no radio manager.
        assert_eq!(
            call(&mut rt, 0, "CommitOptions", &[0, opts]),
            g::AEE_EUNSUPPORTED
        );
    }

    #[test]
    fn a_profile_from_the_platform_loads_into_an_options_object_and_comes_back_out() {
        let mut rt = super::super::Runtime::new();
        rt.radio = Box::new(TestRadio);
        let opts = rt.cpu.mem.alloc_zeroed(8).expect("an options object");
        assert_eq!(call(&mut rt, 0, "LoadOptions", &[1, opts]), g::AEE_SUCCESS);
        assert_eq!(call(&mut rt, 0, "EnumProfileInit", &[]), g::AEE_SUCCESS);
        let out = rt.cpu.mem.alloc_zeroed(4).expect("a word");
        assert_eq!(call(&mut rt, 0, "EnumNextProfile", &[out]), g::AEE_SUCCESS);
        assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), 1);

        // `GetOpt` answers the loaded channel and the loaded SSID.
        let word = rt.cpu.mem.alloc_zeroed(4).expect("a value");
        let opt = rt.cpu.mem.alloc_zeroed(8).expect("an xOpt");
        rt.cpu.mem.write_u32(opt, OPT_CHANNEL as u32).unwrap();
        rt.cpu.mem.write_u32(opt + 4, word).unwrap();
        assert_eq!(
            call_opts(&mut rt, opts, "GetOpt", &[OPT_CHANNEL as u32, opt]),
            g::AEE_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u32(word).unwrap(), 6);

        let text = rt.cpu.mem.alloc_zeroed(64).expect("a string buffer");
        rt.cpu.mem.write_u32(opt, OPT_SSID as u32).unwrap();
        rt.cpu.mem.write_u32(opt + 4, text).unwrap();
        assert_eq!(
            call_opts(&mut rt, opts, "GetOpt", &[OPT_SSID as u32, opt]),
            g::AEE_SUCCESS
        );
        let units = rt.cpu.mem.read_u16str(text, 8).unwrap();
        let ssid: String = units
            .into_iter()
            .map(|unit| char::from_u32(u32::from(unit)).unwrap_or('\u{fffd}'))
            .collect();
        assert_eq!(ssid, "Cafe");

        // An option the profile does not carry is `ENOSUCH`, not an empty answer.
        assert_eq!(
            call_opts(&mut rt, opts, "GetOpt", &[OPT_DEFAULT_GATEWAY as u32, opt]),
            g::AEE_ENOSUCH
        );
        // And the platform's counters are what `GetStatistics` reports.
        let stats = rt.cpu.mem.alloc_zeroed(12).expect("statistics");
        assert_eq!(call(&mut rt, 0, "GetStatistics", &[stats]), g::AEE_SUCCESS);
        assert_eq!(rt.cpu.mem.read_u32(stats + 4).unwrap(), 10);
        assert_eq!(rt.cpu.mem.read_u32(stats + 8).unwrap(), 20);
    }

    #[test]
    fn the_wifi_classes_are_created_rather_than_refused() {
        use crate::abi;
        let mut rt = super::super::Runtime::new();
        let create = abi::method_of("IShell", "CreateInstance").expect("a method");
        for cls in [g::AEECLSID_WIFI, g::AEECLSID_WIFI_313, g::AEECLSID_WIFI_OPTS] {
            let slot = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
            rt.cpu.r[0] = rt.shell;
            rt.cpu.r[1] = cls;
            rt.cpu.r[2] = slot;
            assert_eq!(rt.dispatch(create, 0).unwrap(), g::AEE_SUCCESS, "{cls:#x}");
            let obj = rt.cpu.mem.read_u32(slot).unwrap();
            assert_ne!(obj, 0, "{cls:#x} hands back an object");
            assert!(rt.hle.object(obj).is_some(), "{cls:#x} is a host object");
        }
    }

    fn call_bt(rt: &mut super::super::Runtime, this: u32, name: &str, args: &[u32]) -> u32 {
        for (slot, value) in args.iter().enumerate() {
            rt.cpu.r[slot + 1] = *value;
        }
        rt.ibtmgr(0, this, "IBTMgr", name).expect("an answer")
    }

    #[test]
    fn a_machine_with_no_bluetooth_radio_answers_off_and_keeps_its_settings() {
        let mut rt = super::super::Runtime::new();
        let state = rt.cpu.mem.alloc_zeroed(4).expect("a word");
        assert_eq!(call_bt(&mut rt, 0, "GetRadioState", &[state]), g::AEE_SUCCESS);
        assert_eq!(rt.cpu.mem.read_u32(state).unwrap(), 0, "no radio at all");

        let settings = rt.cpu.mem.alloc_zeroed(80).expect("settings");
        assert_eq!(
            call_bt(&mut rt, 0, "GetLocalSettings", &[0, settings]),
            g::AEE_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u8(settings + 6).unwrap(), 0, "no name");

        // No event is queued, and the read-only machine refuses to change the adapter.
        assert_eq!(call_bt(&mut rt, 0, "GetEvent", &[0, 0]), g::AEE_ENOSUCH);
        assert_eq!(
            call_bt(&mut rt, 0, "SetName", &[settings]),
            g::AEE_EUNSUPPORTED
        );
    }

    #[test]
    fn the_platforms_bluetooth_radio_and_name_are_what_a_title_reads() {
        let mut rt = super::super::Runtime::new();
        rt.radio = Box::new(TestRadio);
        let state = rt.cpu.mem.alloc_zeroed(4).expect("a word");
        assert_eq!(call_bt(&mut rt, 0, "GetRadioState", &[state]), g::AEE_SUCCESS);
        assert_eq!(rt.cpu.mem.read_u32(state).unwrap(), g::AEEBT_RADIO_IDLE);

        let settings = rt.cpu.mem.alloc_zeroed(80).expect("settings");
        assert_eq!(
            call_bt(&mut rt, 0, "GetLocalSettings", &[0, settings]),
            g::AEE_SUCCESS
        );
        let name: String = (0..9)
            .map(|index| char::from(rt.cpu.mem.read_u8(settings + 6 + index).unwrap()))
            .collect();
        assert_eq!(name, "QuoinLink");
        assert_eq!(rt.cpu.mem.read_u8(settings + 15).unwrap(), 0, "terminated");

        // The class is created, not refused.
        use crate::abi;
        let create = abi::method_of("IShell", "CreateInstance").expect("a method");
        let slot = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
        rt.cpu.r[0] = rt.shell;
        rt.cpu.r[1] = g::AEECLSID_BTMgr;
        rt.cpu.r[2] = slot;
        assert_eq!(rt.dispatch(create, 0).unwrap(), g::AEE_SUCCESS);
        let object = rt.cpu.mem.read_u32(slot).unwrap();
        assert_ne!(object, 0);
        assert!(rt.hle.object(object).is_some());
    }

    fn call_ibt(rt: &mut super::super::Runtime, this: u32, name: &str, args: &[u32]) -> u32 {
        // `IBT::Command` takes six arguments after `this`: three registers and three stack words,
        // which is the AAPCS layout `Runtime::args` reads. A bare runtime has no stack yet.
        if rt.cpu.r[13] == 0 {
            rt.cpu.r[13] = rt.cpu.mem.alloc_zeroed(32).expect("a stack");
        }
        for (slot, value) in args.iter().enumerate() {
            if slot < 3 {
                rt.cpu.r[slot + 1] = *value;
            } else {
                let at = rt.cpu.r[13] + ((slot - 3) as u32) * 4;
                rt.cpu.mem.write_u32(at, *value).expect("stack");
            }
        }
        rt.ibt(0, this, "IBT", name).expect("an answer")
    }

    #[test]
    fn the_command_channel_answers_the_radio_state_and_refuses_the_rest() {
        let mut rt = super::super::Runtime::new();
        rt.radio = Box::new(TestRadio);
        let state = rt.cpu.mem.alloc_zeroed(4).expect("a word");
        assert_eq!(
            call_ibt(
                &mut rt,
                0,
                "Command",
                &[g::AEEBT_CMD_GET_RADIO_STATE, 0, 0, 0, state, 4]
            ),
            g::AEE_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u32(state).unwrap(), g::AEEBT_RADIO_IDLE);

        // A buffer too small for the answer is a parameter error, not a truncated write.
        assert_eq!(
            call_ibt(
                &mut rt,
                0,
                "Command",
                &[g::AEEBT_CMD_GET_RADIO_STATE, 0, 0, 0, state, 2]
            ),
            g::AEE_EBADPARM
        );

        let info = rt.cpu.mem.alloc_zeroed(40).expect("local info");
        assert_eq!(
            call_ibt(
                &mut rt,
                0,
                "Command",
                &[g::AEEBT_CMD_GET_LOCAL_INFO, 0, 0, 0, info, 40]
            ),
            g::AEE_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u32(info).unwrap(), 0, "no invented identity");

        assert_eq!(
            call_ibt(
                &mut rt,
                0,
                "Command",
                &[g::AEEBT_CMD_SET_LOCAL_NAME, 0, 0, 0, 0, 0]
            ),
            g::AEE_EUNSUPPORTED
        );
        assert_eq!(
            call_ibt(
                &mut rt,
                0,
                "Command",
                &[g::AEEBT_CMD_GET_NOTIF_DATA, 0, 0, 0, 0, 0]
            ),
            g::AEE_ENOSUCH
        );
        // The device database is served now (its own test covers the enumeration); an unknown
        // class is still refused and the slot cleared.
        let slot = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
        assert_eq!(
            call_ibt(&mut rt, 0, "GetObject", &[g::AEECLSID_WIFI, 0, 0, slot]),
            g::AEE_EUNSUPPORTED
        );
        assert_eq!(rt.cpu.mem.read_u32(slot).unwrap(), 0, "and the slot is cleared");
    }

    #[test]
    fn the_manager_can_be_fetched_from_the_command_channel_as_the_headers_show() {
        let mut rt = super::super::Runtime::new();
        rt.radio = Box::new(TestRadio);
        let bt = rt
            .hle
            .new_object(&mut rt.cpu.mem, "IBT", g::AEECLSID_BT, 8, 4, &[])
            .expect("an IBT object");
        let slot = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
        set_args(&mut rt, &[g::AEECLSID_BTMgr, 0, 0, slot]);
        assert_eq!(
            rt.ibt(0, bt, "IBT", "GetObject").expect("an answer"),
            g::AEE_SUCCESS
        );
        let manager = rt.cpu.mem.read_u32(slot).expect("an object");
        assert_ne!(manager, 0);
        // The object handed out is the manager: it answers `GetRadioState` from the same host.
        let state = rt.cpu.mem.alloc_zeroed(4).expect("a word");
        for (slot, value) in [state].iter().enumerate() {
            rt.cpu.r[slot + 1] = *value;
        }
        assert_eq!(
            rt.ibtmgr(0, manager, "IBTMgr", "GetRadioState").expect("an answer"),
            g::AEE_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u32(state).unwrap(), g::AEEBT_RADIO_IDLE);
    }

    #[test]
    fn the_mp_class_factory_hands_out_the_radio_and_the_spp_profile() {
        let mut rt = super::super::Runtime::new();
        rt.radio = Box::new(TestRadio);
        let factory = rt
            .hle
            .new_object(
                &mut rt.cpu.mem,
                "IBTClassFactory",
                g::AEECLSID_BTClassFactory,
                8,
                4,
                &[],
            )
            .expect("a factory");
        let out = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
        set_args(&mut rt, &[g::AEEIID_IBTRadio, out]);
        assert_eq!(
            rt.ibt_class_factory(0, factory, "IBTClassFactory", "GetInterface")
                .expect("an answer"),
            g::AEE_SUCCESS
        );
        let radio = rt.cpu.mem.read_u32(out).expect("a radio object");
        assert_ne!(radio, 0);
        let state = rt.cpu.mem.alloc_zeroed(4).expect("a word");
        rt.cpu.r[1] = state;
        assert_eq!(
            rt.ibt_radio(0, radio, "IBTRadio", "RetrieveState").expect("an answer"),
            g::AEE_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u32(state).unwrap(), g::AEEBT_RADIO_IDLE);

        // The manager answers the same state through `RetrieveState(state, result)`.
        set_args(&mut rt, &[g::AEEIID_IBTMgr1, out]);
        rt.ibt_class_factory(0, factory, "IBTClassFactory", "GetInterface")
            .expect("an answer");
        let manager = rt.cpu.mem.read_u32(out).expect("a manager object");
        let result = rt.cpu.mem.alloc_zeroed(4).expect("a result");
        rt.cpu.r[1] = state;
        rt.cpu.r[2] = result;
        assert_eq!(
            rt.ibt_mgr1(0, manager, "IBTMgr1", "RetrieveState").expect("an answer"),
            g::AEE_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u32(result).unwrap(), g::AEEBT_RESULT_SUCCESS);

        // The SPP client comes out of `GetProfile`.
        set_args(&mut rt, &[g::AEEIID_BT_SPP_CLIENT, 0, out]);
        assert_eq!(
            rt.ibt_class_factory(0, factory, "IBTClassFactory", "GetProfile")
                .expect("an answer"),
            g::AEE_SUCCESS
        );
        assert_ne!(rt.cpu.mem.read_u32(out).unwrap(), 0);

        // An IID the machine cannot back is refused and the slot cleared.
        rt.cpu.mem.write_u32(out, 0xdeadbeef).unwrap();
        set_args(&mut rt, &[g::AEECLSID_WIFI, out]);
        assert_eq!(
            rt.ibt_class_factory(0, factory, "IBTClassFactory", "GetInterface")
                .expect("an answer"),
            g::AEE_EUNSUPPORTED
        );
        assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), 0);

        let discoverer = rt
            .hle
            .new_object(
                &mut rt.cpu.mem,
                "IBTDiscoverer",
                g::AEECLSID_BTClassFactory,
                8,
                4,
                &[],
            )
            .expect("a discoverer");
        assert_eq!(
            rt.ibt_discoverer(0, discoverer, "IBTDiscoverer", "StartDeviceSearch")
                .expect("an answer"),
            g::AEE_EUNSUPPORTED
        );
    }

    #[test]
    fn the_device_database_enumerates_the_machines_devices() {
        let mut rt = super::super::Runtime::new();
        rt.radio = Box::new(TestRadio);
        let bt = rt
            .hle
            .new_object(&mut rt.cpu.mem, "IBT", g::AEECLSID_BT, 8, 4, &[])
            .expect("an IBT object");
        let slot = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
        set_args(&mut rt, &[g::AEEIID_BT_DEV_DB, 0, 0, slot]);
        assert_eq!(
            rt.ibt(0, bt, "IBT", "GetObject").expect("an answer"),
            g::AEE_SUCCESS
        );
        let devdb = rt.cpu.mem.read_u32(slot).expect("an object");
        assert_ne!(devdb, 0);

        fn devdb_call(rt: &mut super::super::Runtime, this: u32, name: &str, args: &[u32]) -> u32 {
            for (index, value) in args.iter().enumerate() {
                rt.cpu.r[index + 1] = *value;
            }
            rt.ibt_devdb(0, this, "IBTDevDB", name).expect("an answer")
        }

        assert_eq!(devdb_call(&mut rt, devdb, "EnumInit", &[0]), g::AEEBT_RESULT_SUCCESS);
        let entry = rt.cpu.mem.alloc_zeroed(52).expect("an entry");
        assert_eq!(
            devdb_call(&mut rt, devdb, "EnumNext", &[entry]),
            g::AEEBT_RESULT_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u8(entry).unwrap(), 1, "bonded");
        assert_eq!(rt.cpu.mem.read_u8(entry + 1).unwrap(), 0, "not connected");
        assert_eq!(rt.cpu.mem.read_bytes(entry + 16, 6).unwrap(), [1, 2, 3, 4, 5, 6]);
        assert_eq!(rt.cpu.mem.read_u32(entry + 16 + 28).unwrap() & 0xffffff, 0x2504);
        // One device in the snapshot, so the second call is the documented end.
        assert_eq!(
            devdb_call(&mut rt, devdb, "EnumNext", &[entry]),
            g::AEEBT_RESULT_ENTRY_NOT_FOUND
        );
        // `Read` looks the device up by the address the caller put in the entry.
        let query = rt.cpu.mem.alloc_zeroed(52).expect("an entry");
        rt.cpu.mem.write_bytes(query + 16, &[1, 2, 3, 4, 5, 6]).unwrap();
        assert_eq!(
            devdb_call(&mut rt, devdb, "Read", &[query]),
            g::AEEBT_RESULT_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u8(query).unwrap(), 1, "filled from the snapshot");
        // Writes belong to the machine's pairing store.
        assert_eq!(devdb_call(&mut rt, devdb, "Add", &[0]), g::AEE_EUNSUPPORTED);
        assert_eq!(
            devdb_call(&mut rt, devdb, "EnumNext", &[0]),
            g::AEEBT_RESULT_BAD_PARAM
        );
    }

    struct OldSppRadio;

    impl RadioHost for OldSppRadio {
        fn spp_open(&mut self, address: [u8; 6], channel: u32) -> Option<u32> {
            (address == [1, 2, 3, 4, 5, 6] && channel == 3).then_some(11)
        }

        fn spp_read(&mut self, _handle: u32, buf: &mut [u8]) -> usize {
            let data = b"hello";
            let take = data.len().min(buf.len());
            buf[..take].copy_from_slice(&data[..take]);
            take
        }

        fn spp_write(&mut self, _handle: u32, data: &[u8]) -> usize {
            data.len()
        }

        fn spp_close(&mut self, _handle: u32) {}
    }

    #[test]
    fn the_spp_server_object_reports_closed_and_refuses_to_listen() {
        let mut rt = super::super::Runtime::new();
        let bt = rt
            .hle
            .new_object(&mut rt.cpu.mem, "IBT", g::AEECLSID_BT, 8, 4, &[])
            .expect("an IBT object");
        let slot = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
        set_args(&mut rt, &[g::AEEIID_BT_SPP_SERVER, 0, 0, slot]);
        assert_eq!(
            rt.ibt(0, bt, "IBT", "GetObject").expect("an answer"),
            g::AEE_SUCCESS
        );
        let server = rt.cpu.mem.read_u32(slot).expect("an object");
        assert_ne!(server, 0);

        let status = rt.cpu.mem.alloc_zeroed(20).expect("status");
        rt.cpu.r[1] = status;
        assert_eq!(
            rt.ibt_spp_server(0, server, "IBTSPPServer", "GetStatus").expect("an answer"),
            g::AEE_SUCCESS
        );
        let state_at = crate::abi::offset_of("BTSPPStatus", "state").expect("table");
        assert_eq!(
            rt.cpu.mem.read_u8(status + state_at).unwrap() as u32,
            g::AEEBTSPP_ST_CLOSED
        );
        assert_eq!(
            rt.ibt_spp_server(0, server, "IBTSPPServer", "EnableService").expect("an answer"),
            g::AEE_EUNSUPPORTED
        );
        let config = rt.cpu.mem.alloc_zeroed(5).expect("config");
        let result = rt.cpu.mem.alloc_zeroed(4).expect("result");
        rt.cpu.r[1] = config;
        rt.cpu.r[2] = result;
        assert_eq!(
            rt.ibt_spp_server(0, server, "IBTSPPServer", "Configure").expect("an answer"),
            g::AEE_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u32(result).unwrap(), 0);
    }

    #[test]
    fn the_old_serial_port_opens_master_mode_and_streams() {
        let mut rt = super::super::Runtime::new();
        rt.radio = Box::new(OldSppRadio);
        let port = rt
            .hle
            .new_object(&mut rt.cpu.mem, "IBTSIOPort", g::AEECLSID_BTSIOPORT, 8, 4, &[])
            .expect("a port");
        let info = rt.cpu.mem.alloc_zeroed(42).expect("connection info");
        rt.cpu.mem.write_u8(info, 1).unwrap(); // bMaster
        rt.cpu.mem.write_bytes(info + 1, &[1, 2, 3, 4, 5, 6]).unwrap();
        rt.cpu.mem.write_u8(info + 7, 3).unwrap(); // server channel
        rt.cpu.r[1] = info;
        assert_eq!(
            rt.ibtsioport(0, port, "IBTSIOPort", "Open").expect("an answer"),
            g::AEE_SUCCESS
        );
        assert_eq!(
            rt.ibtsioport(0, port, "IBTSIOPort", "GetState").expect("an answer"),
            g::AEEBT_ST_CONNECTED
        );
        let buffer = rt.cpu.mem.alloc_zeroed(8).expect("a buffer");
        rt.cpu.r[1] = buffer;
        rt.cpu.r[2] = 8;
        assert_eq!(
            rt.ibtsioport(0, port, "IBTSIOPort", "Read").expect("an answer"),
            5
        );
        assert_eq!(rt.cpu.mem.read_bytes(buffer, 5).unwrap(), b"hello");
        // The channel and the address the pack asked for are what reached the host: `OldSppRadio`
        // only opens for exactly those, and the state above proves it did.
        rt.cpu.mem.write_u8(info, 1).unwrap();
        rt.cpu.mem.write_u8(info + 7, 9).unwrap(); // a channel the host will not open
        rt.cpu.r[1] = info;
        assert_eq!(
            rt.ibtsioport(0, port, "IBTSIOPort", "Open").expect("an answer"),
            g::AEE_EFAILED
        );
        assert_eq!(
            rt.ibtsioport(0, port, "IBTSIOPort", "GetState").expect("an answer"),
            g::AEEBT_ST_CLOSED
        );
    }

    #[test]
    fn the_old_bluetooth_tables_keep_their_slots() {
        // The 2.x/3.1.2 set was added to the tables by hand from `AEEBTSio.h` / `AEEBTSDP.h` /
        // `AEEBTAG.h`; these slots are what a pack compiled against those headers calls.
        use crate::abi;
        let sio = ["Read", "Readable", "Write", "Writeable", "GetLastError", "Open", "GetState"];
        for (index, name) in sio.iter().enumerate() {
            let slot = abi::slot_of("IBTSIOPort", name).expect("a method");
            assert_eq!(slot, 3 + index as u32, "{name}");
        }
        let sdp = ["DiscoverDevices", "GetRemoteServerChannel", "GetDeviceName"];
        for (index, name) in sdp.iter().enumerate() {
            let slot = abi::slot_of("IBTSDP", name).expect("a method");
            assert_eq!(slot, 3 + index as u32, "{name}");
        }
        let ag = ["Open", "SendCommand", "GetEvent", "GetLastError"];
        for (index, name) in ag.iter().enumerate() {
            let slot = abi::slot_of("IBTAG", name).expect("a method");
            assert_eq!(slot, 2 + index as u32, "{name}");
        }
    }

    #[test]
    fn the_old_bluetooth_classes_are_created_and_refuse_what_they_cannot_do() {
        use crate::abi;
        let mut rt = super::super::Runtime::new();
        let create = abi::method_of("IShell", "CreateInstance").expect("a method");
        for cls in [g::AEECLSID_BTSIOPORT, g::AEECLSID_BTSDP, g::AEECLSID_BTAG] {
            let slot = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
            rt.cpu.r[0] = rt.shell;
            rt.cpu.r[1] = cls;
            rt.cpu.r[2] = slot;
            assert_eq!(rt.dispatch(create, 0).unwrap(), g::AEE_SUCCESS, "{cls:#x}");
            assert_ne!(rt.cpu.mem.read_u32(slot).unwrap(), 0, "{cls:#x}");
        }
        // A fresh port says CLOSED, and slave mode (publishing a service) is refused rather than
        // faked.
        assert_eq!(
            rt.ibtsioport(0, 0, "IBTSIOPort", "GetState").expect("an answer"),
            g::AEEBT_ST_CLOSED
        );
        let info = rt.cpu.mem.alloc_zeroed(42).expect("connection info");
        rt.cpu.r[1] = info; // bMaster = 0
        assert_eq!(
            rt.ibtsioport(0, 0, "IBTSIOPort", "Open").expect("an answer"),
            g::AEE_EUNSUPPORTED
        );
        assert_eq!(
            rt.ibtsdp(0, 0, "IBTSDP", "GetDeviceName").expect("an answer"),
            g::AEE_EUNSUPPORTED
        );
        assert_eq!(
            rt.ibtag(0, 0, "IBTAG", "SendCommand").expect("an answer"),
            g::AEE_EUNSUPPORTED
        );
    }

    #[test]
    fn the_bt_interfaces_are_created_rather_than_refused() {
        use crate::abi;
        let mut rt = super::super::Runtime::new();
        let create = abi::method_of("IShell", "CreateInstance").expect("a method");
        for cls in [g::AEECLSID_BT, g::AEECLSID_BTMgr] {
            let slot = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
            rt.cpu.r[0] = rt.shell;
            rt.cpu.r[1] = cls;
            rt.cpu.r[2] = slot;
            assert_eq!(rt.dispatch(create, 0).unwrap(), g::AEE_SUCCESS, "{cls:#x}");
            assert_ne!(rt.cpu.mem.read_u32(slot).unwrap(), 0, "{cls:#x}");
        }
    }

    #[derive(Default)]
    struct SppRadio {
        written: Vec<u8>,
    }

    impl RadioHost for SppRadio {
        fn spp_open(&mut self, _address: [u8; 6], _channel: u32) -> Option<u32> {
            Some(7)
        }

        fn spp_read(&mut self, _handle: u32, buf: &mut [u8]) -> usize {
            let data = b"hello";
            let take = data.len().min(buf.len());
            buf[..take].copy_from_slice(&data[..take]);
            take
        }

        fn spp_write(&mut self, _handle: u32, data: &[u8]) -> usize {
            self.written.extend_from_slice(data);
            data.len()
        }

        fn spp_close(&mut self, _handle: u32) {}
    }

    fn set_args(rt: &mut super::super::Runtime, args: &[u32]) {
        if rt.cpu.r[13] == 0 {
            rt.cpu.r[13] = rt.cpu.mem.alloc_zeroed(64).expect("a stack");
        }
        for (index, value) in args.iter().enumerate() {
            if index < 3 {
                rt.cpu.r[index + 1] = *value;
            } else {
                let at = rt.cpu.r[13] + ((index - 3) as u32) * 4;
                rt.cpu.mem.write_u32(at, *value).expect("stack");
            }
        }
    }

    fn spp_call(rt: &mut super::super::Runtime, this: u32, name: &str, args: &[u32]) -> u32 {
        set_args(rt, args);
        rt.ibt_spp_client(0, this, "IBTSPPClient", name)
            .expect("an answer")
    }

    #[test]
    fn an_spp_client_connects_streams_and_disconnects() {
        let mut rt = super::super::Runtime::new();
        rt.radio = Box::new(SppRadio::default());
        // `IBT::GetObject(AEEIID_BT_SPP_CLIENT)` hands the client object over.
        let bt = rt
            .hle
            .new_object(&mut rt.cpu.mem, "IBT", g::AEECLSID_BT, 8, 4, &[])
            .expect("an IBT object");
        let slot = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
        set_args(&mut rt, &[g::AEEIID_BT_SPP_CLIENT, 0, 0, slot]);
        assert_eq!(
            rt.ibt(0, bt, "IBT", "GetObject").expect("an answer"),
            g::AEE_SUCCESS
        );
        let spp = rt.cpu.mem.read_u32(slot).expect("an object");
        assert_ne!(spp, 0);

        let address = rt.cpu.mem.alloc_zeroed(6).expect("an address");
        let result = rt.cpu.mem.alloc_zeroed(4).expect("a result");
        assert_eq!(
            spp_call(&mut rt, spp, "Connect", &[address, 1, result, 0]),
            g::AEE_SUCCESS
        );
        assert_eq!(rt.cpu.mem.read_u32(result).unwrap(), 0, "the link came up");

        let status = rt.cpu.mem.alloc_zeroed(20).expect("status");
        assert_eq!(spp_call(&mut rt, spp, "GetStatus", &[status]), g::AEE_SUCCESS);
        let state_at = crate::abi::offset_of("BTSPPStatus", "state").expect("table");
        let stream_at = crate::abi::offset_of("BTSPPStatus", "streamID").expect("table");
        let channel_at = crate::abi::offset_of("BTSPPStatus", "uChannel").expect("table");
        assert_eq!(
            rt.cpu.mem.read_u8(status + state_at).unwrap() as u32,
            g::AEEBTSPP_ST_CONNECTED
        );
        assert_eq!(rt.cpu.mem.read_u16(status + stream_at).unwrap(), 7);
        assert_eq!(rt.cpu.mem.read_u32(status + channel_at).unwrap(), 1);

        let buffer = rt.cpu.mem.alloc_zeroed(8).expect("a read buffer");
        assert_eq!(spp_call(&mut rt, spp, "Read", &[buffer, 8]), 5);
        let text = rt.cpu.mem.read_bytes(buffer, 5).unwrap();
        assert_eq!(text, b"hello");

        let out = rt.cpu.mem.alloc_zeroed(3).expect("a write buffer");
        rt.cpu.mem.write_bytes(out, b"abc").unwrap();
        assert_eq!(spp_call(&mut rt, spp, "Write", &[out, 3]), 3);

        assert_eq!(spp_call(&mut rt, spp, "Disconnect", &[result, 0]), g::AEE_SUCCESS);
        assert_eq!(spp_call(&mut rt, spp, "GetStatus", &[status]), g::AEE_SUCCESS);
        assert_eq!(
            rt.cpu.mem.read_u8(status + state_at).unwrap() as u32,
            g::AEEBTSPP_ST_DISCONNECTED
        );
    }

    #[test]
    fn a_machine_with_no_spp_transport_reports_the_open_error() {
        let mut rt = super::super::Runtime::new();
        let bt = rt
            .hle
            .new_object(&mut rt.cpu.mem, "IBT", g::AEECLSID_BT, 8, 4, &[])
            .expect("an IBT object");
        let slot = rt.cpu.mem.alloc_zeroed(4).expect("a slot");
        set_args(&mut rt, &[g::AEEIID_BT_SPP_CLIENT, 0, 0, slot]);
        rt.ibt(0, bt, "IBT", "GetObject").expect("an answer");
        let spp = rt.cpu.mem.read_u32(slot).expect("an object");

        let address = rt.cpu.mem.alloc_zeroed(6).expect("an address");
        let result = rt.cpu.mem.alloc_zeroed(4).expect("a result");
        assert_eq!(
            spp_call(&mut rt, spp, "Connect", &[address, 1, result, 0]),
            g::AEE_SUCCESS
        );
        assert_ne!(rt.cpu.mem.read_u32(result).unwrap(), 0, "and it says why");
        let status = rt.cpu.mem.alloc_zeroed(20).expect("status");
        spp_call(&mut rt, spp, "GetStatus", &[status]);
        let state_at = crate::abi::offset_of("BTSPPStatus", "state").expect("table");
        assert_eq!(
            rt.cpu.mem.read_u8(status + state_at).unwrap() as u32,
            g::AEEBTSPP_ST_OPEN_ERROR
        );
        // Reading and writing on a stream that never opened do nothing rather than fault.
        let buffer = rt.cpu.mem.alloc_zeroed(4).expect("a buffer");
        assert_eq!(spp_call(&mut rt, spp, "Read", &[buffer, 4]), 0);
        assert_eq!(spp_call(&mut rt, spp, "Write", &[buffer, 4]), 0);
    }

    // --- the C seam -----------------------------------------------------------------------

    use std::sync::atomic::{AtomicU32, Ordering};

    struct CTestRadio {
        profiles: Vec<u32>,
        committed: AtomicU32,
        commits: AtomicU32,
        stats: (u32, u32),
    }

    unsafe extern "C" fn c_profiles(ctx: *mut core::ffi::c_void, out: *mut u32, cap: usize) -> usize {
        // SAFETY: the callback is only ever called with the pointer the struct was built from.
        let radio = unsafe { &*(ctx as *const CTestRadio) };
        if !out.is_null() {
            for (index, id) in radio.profiles.iter().take(cap).enumerate() {
                unsafe { *out.add(index) = *id };
            }
        }
        radio.profiles.len()
    }

    unsafe extern "C" fn c_load(
        ctx: *mut core::ffi::c_void,
        id: u32,
        out: *mut QuoinWifiOpt,
        cap: usize,
    ) -> usize {
        let _ = ctx;
        if id != 9 {
            return 0;
        }
        if out.is_null() || cap == 0 {
            return 1;
        }
        // SAFETY: `out` has room for one option, as the count above said.
        unsafe {
            let slot = &mut *out;
            slot.id = OPT_CHANNEL;
            slot.kind = 0;
            slot.word = 11;
            slot.text = std::ptr::null();
        }
        1
    }

    unsafe extern "C" fn c_commit(
        ctx: *mut core::ffi::c_void,
        id: u32,
        options: *const QuoinWifiOpt,
        count: usize,
    ) -> u32 {
        // SAFETY: the callback is called with the manager's own context and its own array.
        let radio = unsafe { &*(ctx as *const CTestRadio) };
        let mut channel = 0;
        for index in 0..count {
            let opt = unsafe { &*options.add(index) };
            if opt.id == OPT_CHANNEL && opt.kind == 0 {
                channel = opt.word;
            }
        }
        radio.committed.store(channel, Ordering::SeqCst);
        radio.commits.store(id, Ordering::SeqCst);
        u32::from(channel == 11)
    }

    unsafe extern "C" fn c_stats(ctx: *mut core::ffi::c_void, tx: *mut u32, rx: *mut u32) {
        // SAFETY: the callback is called with the manager's own context.
        let radio = unsafe { &*(ctx as *const CTestRadio) };
        unsafe {
            *tx = radio.stats.0;
            *rx = radio.stats.1;
        }
    }

    fn c_radio(radio: &CTestRadio) -> CRadio {
        CRadio::new(QuoinRadioHost {
            ctx: radio as *const CTestRadio as *mut core::ffi::c_void,
            wifi_profiles: Some(c_profiles),
            wifi_load: Some(c_load),
            wifi_commit: Some(c_commit),
            wifi_statistics: Some(c_stats),
            bt_radio_state: None,
            bt_name: None,
            bt_devices: None,
            internal_network: None,
            spp_open: None,
            spp_read: None,
            spp_write: None,
            spp_close: None,
        })
    }

    #[test]
    fn the_c_seam_carries_profiles_statistics_and_a_commit() {
        let radio = CTestRadio {
            profiles: vec![3, 7],
            committed: AtomicU32::new(0),
            commits: AtomicU32::new(0),
            stats: (5, 9),
        };
        let mut host = c_radio(&radio);
        assert_eq!(host.wifi_profiles(), vec![3, 7]);
        assert_eq!(host.wifi_statistics(), (5, 9));

        let loaded = host.wifi_load(9).expect("profile 9");
        assert_eq!(loaded.get(OPT_CHANNEL), Some(&WifiValue::U32(11)));
        assert!(host.wifi_load(4).expect("an empty profile").is_empty());

        let mut edited = loaded.clone();
        edited.set(OPT_CHANNEL, WifiValue::U32(11));
        assert!(host.wifi_commit(9, &edited));
        assert_eq!(radio.commits.load(Ordering::SeqCst), 9);
        assert_eq!(radio.committed.load(Ordering::SeqCst), 11);

        // A manager that leaves a callback out answers the no-radio shape for that door, not a
        // fabricated answer.
        let bare = CRadio::new(QuoinRadioHost {
            ctx: std::ptr::null_mut(),
            wifi_profiles: None,
            wifi_load: None,
            wifi_commit: None,
            wifi_statistics: None,
            bt_radio_state: None,
            bt_name: None,
            bt_devices: None,
            internal_network: None,
            spp_open: None,
            spp_read: None,
            spp_write: None,
            spp_close: None,
        });
        assert!(bare.wifi_profiles().is_empty());
        assert!(bare.wifi_load(0).is_none());
        assert_eq!(bare.wifi_statistics(), (0, 0));
    }

    #[test]
    fn a_managers_utf16_string_is_read_to_its_nul() {
        let units = [u16::from(b'C'), u16::from(b'a'), u16::from(b'f'), u16::from(b'e'), 0];
        assert_eq!(read_c_text(units.as_ptr()), "Cafe");
        assert_eq!(read_c_text(std::ptr::null()), "");
    }

    #[test]
    fn a_machine_without_a_radio_answers_nothing_rather_than_inventing_a_profile() {
        let radio = NoRadio;
        assert!(radio.wifi_profiles().is_empty());
        assert!(radio.wifi_load(0).is_none());
        assert_eq!(radio.wifi_statistics(), (0, 0));
    }
}
