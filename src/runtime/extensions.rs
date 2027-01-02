use super::*;

impl Runtime {
    /// An extension slot is an ABI escape hatch, not a capability in itself. No published
    /// selector in the supported headers gives these reserved entries an operation to perform.
    /// Carrier interfaces keep their own vtables; they must not be guessed from this slot name.
    pub(super) fn reserved_extension(&mut self, iface: &str) -> Result<u32, Error> {
        if iface == "IShell::Obsolete" {
            self.display.note(format!(
                "{iface}: reserved shell slot ({:?}); unsupported",
                self.device.service_spec
            ));
        } else {
            let selector = self.arg(1)?;
            self.display.note(format!(
                "{iface}::ExtFunc selector={selector:#010x} ({:?}): no supported extension contract",
                self.device.service_spec
            ));
        }
        Ok(g::AEE_EUNSUPPORTED)
    }
}
