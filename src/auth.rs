//! Authorization profiles for paid/premium content, and the one decision point a virtual
//! `iPremium` provider consults.
//!
//! The sample set is EZ-appli: A carrier's paid store. Some titles check a subscription through the
//! preinstalled iPremium middleware, and a handset without that subscription refuses to start them.
//! A profile says, locally and explicitly, which titles this run may open and under what identity.
//! It is deliberately **not** a hidden bypass: no profile means the reference behavior (a real library
//! answers the class, or the shell refuses it), the default is `deny`, and every decision names the
//! app and the simulated subscriber.
//!
//! Scope: use it for content you are entitled to run (a defunct service, your own purchases). The
//! host ships no keys, signatures or license data, and this is not a way to reach a live store.

use std::path::Path;

use crate::json::{self, Value};

/// The carrier iPremium's class, as the guest packs ask for it. The private middleware lives in a
/// preinstalled library; when a run has no image for it, the authorization provider answers instead.
pub const AEECLSID_KDDIPREMIUM: u32 = 0x01088b1d;

/// The older iPremium class the reference middleware publishes for the same provider.
///
/// A title built against the 4.01 middleware asks `IShell::CreateInstance(0x01057b58)` and then
/// calls the authorization slot on the object it gets back. When no `ipremium.mod` is loaded, this
/// is the class the host can answer with the same virtual premium object as
/// [`AEECLSID_KDDIPREMIUM`].
pub const AEECLSID_IPREMIUM: u32 = 0x01057b58;

/// au's paid-content (`collect`) class, the one a Konami/Sony title asks for before it will start.
///
/// Present in the carrier build (a class-id table beside the
/// `fs:/mod/` path table) and absent from UBJQ40405 — a platform class of that au generation. The
/// packs that ask carry no image of it: `a guest module`'s own `AEEClsCreateInstance` answers every
/// class but its applet with `AEE_EFAILED` and never hands one back to the shell, so on a handset the
/// shell has to answer before the module is asked at all.
pub const AEECLSID_AU_COLLECT: u32 = 0x0102f14b;

/// What a run may do with one title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Refused: the pack sees the same failure a handset without a subscription produces.
    Deny,
    /// Reserved for a trial answer once one is known. It does not grant access today.
    Trial,
    /// Allowed: the authorization slot answers success.
    Authorized,
}

impl Decision {
    pub fn name(self) -> &'static str {
        match self {
            Decision::Deny => "deny",
            Decision::Trial => "trial",
            Decision::Authorized => "authorized",
        }
    }

    fn parse(text: &str) -> Option<Decision> {
        match text {
            "deny" => Some(Decision::Deny),
            "trial" => Some(Decision::Trial),
            "authorized" | "authorised" => Some(Decision::Authorized),
            _ => None,
        }
    }

    /// Whether the authorization slot reports success.
    pub fn allows(self) -> bool {
        matches!(self, Decision::Authorized)
    }
}

/// One title in the profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppRule {
    pub id: String,
    pub mode: Decision,
    pub note: Option<String>,
}

/// A run's authorization profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// The simulated The carrier subscriber number, also fed to `AEE_DEVICEITEM_CARRIER_KDDI_SUBSCRIBER_NO`.
    pub subscriber_number: Option<String>,
    /// The simulated subscriber user id, kept for the audit line.
    pub user_id: Option<String>,
    /// What an unlisted title gets. `deny` unless the file says otherwise.
    pub default: Decision,
    pub apps: Vec<AppRule>,
}

impl Profile {
    pub fn read(path: &Path) -> Result<Profile, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_json(&text, path)
    }

    pub fn from_json(text: &str, source: &Path) -> Result<Profile, String> {
        let value = json::parse(text).map_err(|e| format!("{}: {e}", source.display()))?;
        let object = value.as_object().ok_or_else(|| {
            format!(
                "{}: an authorization profile must be a JSON object, found {}",
                source.display(),
                value.kind()
            )
        })?;
        let mut profile = Profile {
            subscriber_number: None,
            user_id: None,
            default: Decision::Deny,
            apps: Vec::new(),
        };
        for (key, value) in object.iter() {
            match key.as_str() {
                "subscriber_number" => {
                    profile.subscriber_number = Some(text_field(value, source, key)?.to_string());
                }
                "user_id" => {
                    profile.user_id = Some(text_field(value, source, key)?.to_string());
                }
                "default" => {
                    profile.default = decision_field(value, source, key)?;
                }
                "apps" => {
                    let items = value.as_array().ok_or_else(|| {
                        format!(
                            "{}: apps must be an array, found {}",
                            source.display(),
                            value.kind()
                        )
                    })?;
                    for (index, item) in items.iter().enumerate() {
                        let fields = item.as_object().ok_or_else(|| {
                            format!(
                                "{}: apps[{index}] must be an object, found {}",
                                source.display(),
                                item.kind()
                            )
                        })?;
                        let id = fields
                            .get("id")
                            .ok_or_else(|| {
                                format!("{}: apps[{index}]: id is required", source.display())
                            })
                            .and_then(|v| text_field(v, source, &format!("apps[{index}].id")))?;
                        let mode = match fields.get("mode") {
                            Some(value) => {
                                decision_field(value, source, &format!("apps[{index}].mode"))?
                            }
                            None => Decision::Authorized,
                        };
                        let note = match fields.get("note") {
                            Some(value) => Some(
                                text_field(value, source, &format!("apps[{index}].note"))?
                                    .to_string(),
                            ),
                            None => None,
                        };
                        if let Some(extra) = fields
                            .iter()
                            .map(|(k, _)| k.as_str())
                            .find(|k| !matches!(*k, "id" | "mode" | "note"))
                        {
                            return Err(format!(
                                "{}: apps[{index}]: unknown field {extra:?}",
                                source.display()
                            ));
                        }
                        if profile.apps.iter().any(|rule| rule.id == id) {
                            return Err(format!(
                                "{}: apps[{index}]: {id:?} appears twice",
                                source.display()
                            ));
                        }
                        profile.apps.push(AppRule {
                            id: id.to_string(),
                            mode,
                            note,
                        });
                    }
                }
                other => {
                    return Err(format!(
                        "{}: unknown field {other:?} in an authorization profile",
                        source.display()
                    ));
                }
            }
        }
        Ok(profile)
    }

    /// The decision for one title: its own rule, else the profile's default.
    pub fn decision_for(&self, app_id: &str) -> Decision {
        self.apps
            .iter()
            .find(|rule| rule.id == app_id)
            .map(|rule| rule.mode)
            .unwrap_or(self.default)
    }
}

fn text_field<'a>(value: &'a Value, source: &Path, field: &str) -> Result<&'a str, String> {
    value.as_str().ok_or_else(|| {
        format!(
            "{}: {field} must be a string, found {}",
            source.display(),
            value.kind()
        )
    })
}

fn decision_field(value: &Value, source: &Path, field: &str) -> Result<Decision, String> {
    let text = text_field(value, source, field)?;
    Decision::parse(text).ok_or_else(|| {
        format!(
            "{}: {field} is deny, trial or authorized, not {text:?}",
            source.display()
        )
    })
}

/// The vtable slots the virtual premium object answers, in the order the reference object lays them.
///
/// Slots 4..8 are the reference middleware's five follow-on requests: the six stages of one Auth
/// transaction are `SANSReq` (slot 3), `SAKNReq`, `SVNSReq`, `SVKNReq`, `SVKYReq` and `SKTReq`, one
/// per vtable word from `+0x0C` to `+0x20`. Slot 9 (`+0x24`) is the event sink: the shipped pack
/// forwards every applet event to it, which is why an object that answers only `Auth` takes the
/// applet down on the first private event.
pub mod premium_slots {
    pub const ADD_REF: u32 = 0;
    pub const RELEASE: u32 = 1;
    pub const QUERY_INTERFACE: u32 = 2;
    pub const AUTH: u32 = 3;
    pub const SAKN_REQ: u32 = 4;
    pub const SVNS_REQ: u32 = 5;
    pub const SVKN_REQ: u32 = 6;
    pub const SVKY_REQ: u32 = 7;
    pub const SKT_REQ: u32 = 8;
    pub const HANDLE_EVENT: u32 = 9;
}

/// The status the reference `Auth` returns when one of its arguments is null. `0x1A` is its
/// "a transaction is already running" answer, which this host never needs: a second `Auth` simply
/// restarts the simulated transaction.
pub const AUTH_NO_ARGUMENT: u32 = 0x1D;

/// The shell event the reference middleware posts when one stage of an Auth transaction finishes.
///
/// `ipremium.mod`'s notifier builds `SendEvent(flags=3, clsApp, 0xC000, wp=stage, dwp=packed)`; the
/// pack's wrapper reads the result record below, not the event, but the event is what tells it a
/// stage is over.
pub const PREMIUM_COMPLETE_EVENT: u32 = 0xC000;

/// The result record the reference middleware fills at the caller's third `Auth` argument.
///
/// Laid out by `sub_11043D0`, which copies four pieces into it in this order: three bytes of
/// `rslt_cd`, four of `rsn_cd`, four more, and thirteen of text. The pack reads only the first two,
/// with `atoi`, and prints `0x100000 + rslt * 1000 + rsn` when `rslt` is not one of the codes it
/// accepts. Writing the two decimal fields is therefore enough for the pack to see an answer.
pub const RESULT_RECORD: usize = 24;

/// The `rslt_cd` values one shipped pack treats as "not an error": it branches on `0`, `70` and `90`
/// and builds the code it shows the user from everything else.
pub mod result_code {
    /// Nothing to do; the stage is simply finished.
    pub const OK: u16 = 0;
    /// The pack asks for one more step of the same transaction.
    pub const MORE: u16 = 70;
    /// The transaction is complete.
    pub const DONE: u16 = 90;
}

/// How many stages one Auth transaction has: `SANS`, `SAKN`, `SVNS`, `SVKN`, `SVKY`, `SKT`.
pub const STAGES: u32 = 6;

/// One in-flight `Auth` transaction on a virtual premium object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transaction {
    /// Where the caller asked for the result record — its third `Auth` argument. `0` means the
    /// caller passed none, and then only the completion event carries the answer.
    pub record: u32,
    /// The stage the last answer was for: `1..=STAGES`.
    pub stage: u32,
}

/// The slots of [`AEECLSID_AU_COLLECT`] this host answers. See [`crate::abi::COLLECT_METHODS`] for
/// which of them any pack has been seen to reach, and why the rest are named by position.
pub mod collect_slots {
    pub const ADD_REF: u32 = 0;
    pub const RELEASE: u32 = 1;
    pub const QUERY_INTERFACE: u32 = 2;
    pub const COMMAND: u32 = 9;
}

#[cfg(test)]
#[path = "test/auth.rs"]
mod tests;
