use super::Runtime;

#[cfg(debug_assertions)]
pub(super) struct AllocationFailure {
    id: u32,
    site: crate::hle::CallSite,
    failures: u32,
    capacity: u32,
    committed: u32,
    available: u32,
    largest: u32,
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy)]
struct HeapBoundary {
    id: u32,
    site: crate::hle::CallSite,
    after: bool,
    checked_steps: u64,
}

#[cfg(debug_assertions)]
#[derive(Default)]
pub(super) struct HeapTrace {
    last_good: Option<HeapBoundary>,
    first_bad: Option<(HeapBoundary, String)>,
    recent: Vec<crate::hle::Call>,
    base: u32,
    bytes: Vec<u8>,
}

impl Runtime {
    /// The heap as first observed corrupted, retained only by the opt-in debug audit.
    pub fn debug_heap_corruption_dump(&self) -> Option<(u32, &[u8])> {
        #[cfg(debug_assertions)]
        {
            let trace = self.debug_heap.as_ref()?;
            trace.first_bad.as_ref()?;
            Some((trace.base, &trace.bytes))
        }
        #[cfg(not(debug_assertions))]
        {
            None
        }
    }

    /// Keep the normal error first so existing error classifiers keep working.
    pub fn error_with_diagnostics(&self, error: &str) -> String {
        match self.debug_report() {
            Some(report) => format!("{error}\n\n{report}\n{}", self.gl.diagnostic_state()),
            None => format!("{error}\n\n{}", self.fault_context_report()),
        }
    }

    /// Release builds also need enough context to distinguish a GL refusal, an
    /// exhausted heap and a guest fault after an error-cleanup path.
    pub fn fault_context_report(&self) -> String {
        use std::fmt::Write;
        let mut report = String::from("QuoinHLE diagnostics v1\n");
        let (pc, regs, cpsr) = self.crash.as_ref().map(|c|(c.pc, &c.regs, c.cpsr)).unwrap_or((self.cpu.pc, &self.cpu.r, self.cpu.cpsr));
        let _ = writeln!(report, "backend={} clock_ms={} steps={} pc={pc:#010x} cpsr={cpsr:#010x} registers={regs:08x?}", self.cpu.backend_name(), self.clock_ms, self.cpu.steps);
        let (capacity, available, largest) = self.cpu.mem.heap_ram_stats();
        let _ = writeln!(report, "heap capacity={capacity} available={available} largest={largest} failures={} max_refused={} audit={:?}", self.cpu.mem.alloc_fails, self.cpu.mem.alloc_fail_max, self.cpu.mem.heap_audit());
        report.push_str(&self.gl.diagnostic_state());
        self.append_service_context(&mut report);
        let calls = self.hle.calls();
        let _ = writeln!(report, "recent_hle={} retained={}", calls.len().min(64), calls.len());
        for call in calls.iter().rev().take(64).rev() {
            let _ = writeln!(report, "{} this={:#010x} args={:08x?} retval={:#010x} steps={}", call.label, call.this, call.args.as_slice(), call.retval, call.steps);
        }
        report
    }

    fn append_service_context(&self, report: &mut String) {
        use std::fmt::Write;
        let calls = self.hle.service_context_calls();
        let start = calls.len().saturating_sub(64);
        let _ = writeln!(report, "service_context_hle={} retained={}", calls.len() - start, calls.len());
        for call in &calls[start..] {
            let _ = write!(report, "context {} this={:#010x} args={:08x?} retval={:#010x} steps={}", call.label, call.this, call.args.as_slice(), call.retval, call.steps);
            #[cfg(debug_assertions)]
            let _ = write!(report, " stub={:#010x} lr={:#010x}", call.site.at, call.site.regs[14]);
            report.push('\n');
        }
    }

    /// A bounded debug report, assembled only when a host asks for a fault report.
    /// It uses the running backend's own state and never replays the guest.
    pub fn debug_report(&self) -> Option<String> {
        #[cfg(debug_assertions)]
        {
            Some(self.build_debug_report())
        }
        #[cfg(not(debug_assertions))]
        {
            None
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn debug_call_site(&self, at: u32) -> crate::hle::CallSite {
        crate::hle::CallSite {
            at,
            pc: self.cpu.pc,
            cpsr: self.cpu.cpsr,
            regs: self.cpu.r,
            steps: self.cpu.steps,
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn debug_record_cancel(&mut self, pc: u32) {
        let mut site = self.debug_call_site(pc);
        site.pc = pc;
        self.debug_cancel_site = Some(site);
    }

    #[cfg(debug_assertions)]
    pub(super) fn debug_check_heap(&mut self, id: u32, site: crate::hle::CallSite, after: bool) {
        let Some(trace) = self.debug_heap.as_mut() else {
            return;
        };
        if trace.first_bad.is_some() {
            return;
        }
        let boundary = HeapBoundary {
            id,
            site,
            after,
            checked_steps: self.cpu.steps,
        };
        if self.cpu.mem.heap_layout_valid() {
            trace.last_good = Some(boundary);
        } else {
            let error = self
                .cpu
                .mem
                .heap_audit()
                .err()
                .unwrap_or_else(|| "invalid heap layout".to_owned());
            trace.first_bad = Some((boundary, error));
            trace.recent = self
                .hle
                .calls()
                .into_iter()
                .rev()
                .take(8)
                .cloned()
                .collect();
            trace.recent.reverse();
            trace.base = self.cpu.mem.heap_floor();
            // A bad heap end must not turn diagnostics into an unbounded allocation.
            let len = self
                .cpu
                .mem
                .heap_high()
                .saturating_sub(trace.base)
                .min(16 * 1024 * 1024);
            trace.bytes = self
                .cpu
                .mem
                .read_bytes(trace.base, len as usize)
                .unwrap_or_default();
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn debug_record_allocation_failure(
        &mut self,
        id: u32,
        site: crate::hle::CallSite,
        before: u32,
    ) {
        let mem = &self.cpu.mem;
        if mem.alloc_fails == before
            || self
                .debug_alloc_failure
                .as_ref()
                .is_some_and(|last| last.failures == mem.alloc_fails)
        {
            return;
        }
        let (capacity, available, largest) = mem.heap_ram_stats();
        self.debug_alloc_failure = Some(AllocationFailure {
            id,
            site,
            failures: mem.alloc_fails,
            capacity,
            committed: mem.heap_high().saturating_sub(mem.heap_floor()),
            available,
            largest,
        });
    }

    #[cfg(debug_assertions)]
    fn build_debug_report(&self) -> String {
        use std::fmt::Write;

        let mut report = String::with_capacity(8192);
        let _ = writeln!(report, "QuoinHLE debug diagnostics v1");
        let _ = writeln!(
            report,
            "backend={} clock_ms={} steps={}",
            self.cpu.backend_name(),
            self.clock_ms,
            self.cpu.steps
        );

        let (pc, cpsr, regs) = if let Some(crash) = &self.crash {
            (crash.pc, crash.cpsr, &crash.regs)
        } else if let Some(site) = &self.debug_cancel_site {
            report.push_str("stop=cancelled\n");
            (site.pc, site.cpsr, &site.regs)
        } else if let Some((_, site)) = &self.debug_fault_call {
            (site.pc, site.cpsr, &site.regs)
        } else {
            (self.cpu.pc, self.cpu.cpsr, &self.cpu.r)
        };
        let _ = writeln!(
            report,
            "pc={pc:#010x} cpsr={cpsr:#010x} mode={}",
            if cpsr & crate::cpu::FLAG_T != 0 {
                "Thumb"
            } else {
                "ARM"
            }
        );
        for (index, value) in regs.iter().enumerate() {
            let _ = write!(report, "r{index}={value:#010x} ");
        }
        report.push('\n');

        if let Some((id, site)) = &self.debug_fault_call {
            let kind = if self.debug_cancel_site.is_some() {
                "interrupted_hle"
            } else {
                "failed_hle"
            };
            let _ = writeln!(
                report,
                "{kind}={} stub={:#010x} lr={:#010x} sp={:#010x} args={:08x?}",
                crate::abi::label(*id),
                site.at,
                site.regs[14],
                site.regs[13],
                &site.regs[..4]
            );
        }
        for (name, address) in [
            ("pc_bytes", pc),
            ("caller_bytes", regs[14].saturating_sub(16) & !1),
        ] {
            if let Ok(bytes) = self.cpu.mem.read_bytes(address, 32) {
                let _ = write!(report, "{name}@{address:#010x}=");
                for byte in bytes {
                    let _ = write!(report, "{byte:02x}");
                }
                report.push('\n');
            }
        }
        if let Ok(bytes) = self.cpu.mem.read_bytes(regs[13], 64) {
            let _ = write!(report, "stack@{:#010x}=", regs[13]);
            for word in bytes.chunks_exact(4) {
                let _ = write!(
                    report,
                    " {:08x}",
                    u32::from_le_bytes(word.try_into().unwrap())
                );
            }
            report.push('\n');
        }

        let mem = &self.cpu.mem;
        let (capacity, available, largest) = mem.heap_ram_stats();
        let _ = writeln!(report,
            "heap capacity={capacity} committed={} available={available} largest={largest} failures={} max_refused={} audit={:?}",
            mem.heap_high().saturating_sub(mem.heap_floor()), mem.alloc_fails,
            mem.alloc_fail_max, mem.heap_audit());
        if let Some(failure) = &self.debug_alloc_failure {
            let _ = writeln!(report,
                "last_allocation_failure steps={} hle={} stub={:#010x} lr={:#010x} args={:08x?} failures={} capacity={} committed={} available={} largest={}",
                failure.site.steps, crate::abi::label(failure.id), failure.site.at,
                failure.site.regs[14], &failure.site.regs[..4], failure.failures,
                failure.capacity, failure.committed, failure.available, failure.largest);
        }
        if let Some(trace) = &self.debug_heap {
            let _ = writeln!(report, "heap_boundary_layout_check=enabled");
            for (name, boundary) in [
                ("heap_last_good", trace.last_good.as_ref()),
                (
                    "heap_first_bad",
                    trace.first_bad.as_ref().map(|(boundary, _)| boundary),
                ),
            ] {
                if let Some(boundary) = boundary {
                    let _ = writeln!(
                        report,
                        "{name} phase={} steps={} hle={} lr={:#010x} args={:08x?}",
                        if boundary.after {
                            "after_hle"
                        } else {
                            "before_hle"
                        },
                        boundary.checked_steps,
                        crate::abi::label(boundary.id),
                        boundary.site.regs[14],
                        &boundary.site.regs[..4]
                    );
                }
            }
            if let Some((_, error)) = &trace.first_bad {
                let _ = writeln!(
                    report,
                    "heap_first_bad_audit={error}\nheap_first_bad_dump base={:#010x} bytes={}",
                    trace.base,
                    trace.bytes.len()
                );
                for call in &trace.recent {
                    let _ = writeln!(
                        report,
                        "corruption_hle steps={} {} lr={:#010x} args={:08x?} return={:#010x}",
                        call.site.steps,
                        call.label,
                        call.site.regs[14],
                        &call.site.regs[..4],
                        call.retval
                    );
                }
            }
        }

        self.append_service_context(&mut report);
        let calls = self.hle.calls();
        let start = calls.len().saturating_sub(24);
        let _ = writeln!(
            report,
            "recent_hle={} total={}",
            calls.len() - start,
            self.hle.call_total()
        );
        for call in &calls[start..] {
            let _ = writeln!(
                report,
                "steps={} {} stub={:#010x} lr={:#010x} args={:08x?} return={:#010x}",
                call.site.steps,
                call.label,
                call.site.at,
                call.site.regs[14],
                call.args.as_slice(),
                call.retval
            );
        }
        let downcalls = self.hle.downcalls();
        for call in &downcalls[downcalls.len().saturating_sub(8)..] {
            let _ = writeln!(
                report,
                "guest_call steps={} entry={:#010x} args={:08x?} return={:#010x}",
                call.steps, call.addr, call.args, call.retval
            );
        }
        for run in self.display.runs.iter().rev().take(8).rev() {
            let face = match self.display.face(run.font) {
                Some(crate::font::Face::Bbf(_)) => "bbf",
                Some(crate::font::Face::Builtin(_)) => "builtin",
                None => "missing",
            };
            let _ = writeln!(report, "text_draw steps={} dest={:#010x} font={:#x} face={} x={} y={} width={} height={} flags={:#x} chars={}",
                run.step, run.dest, run.font, face, run.x, run.y, run.width, run.height, run.flags, run.text.chars().count());
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{abi, layout};

    fn helper(name: &str) -> u32 {
        abi::helper_id(abi::offset_of("AEEHelperFuncs", name).unwrap())
    }

    #[cfg(debug_assertions)]
    #[test]
    fn heap_trace_identifies_a_host_overwrite_and_keeps_the_first_damaged_bytes() {
        let mut rt = Runtime::new();
        rt.debug_heap = Some(HeapTrace::default());
        rt.cpu.r[0] = 32;
        let block = rt.dispatch(helper("malloc"), layout::STUB_BASE).unwrap();
        // The test heap guards node headers at the store. Overwrite the arena's end word
        // through a real host copy instead, so dispatch's before/after checks are exercised.
        let header = rt.cpu.mem.heap_floor() + 16;
        let original = rt.cpu.mem.read_u32(header).unwrap();
        let damaged = rt.cpu.mem.heap_floor() + 128;
        rt.cpu.mem.write_u32(block, damaged).unwrap();
        rt.cpu.r[..3].copy_from_slice(&[header, block, 4]);
        rt.cpu.r[14] = 0x1000_5001;
        rt.dispatch(helper("memmove"), layout::STUB_BASE).unwrap();
        let trace = rt.debug_heap.as_ref().unwrap();
        let (bad, _) = trace.first_bad.as_ref().unwrap();
        assert!(bad.after);
        assert_eq!(bad.id, helper("memmove"));
        assert_eq!(trace.last_good.unwrap().id, helper("memmove"));
        assert!(!trace.last_good.unwrap().after);
        let offset = (header - trace.base) as usize;
        assert_eq!(&trace.bytes[offset..offset + 4], &damaged.to_le_bytes());
        rt.cpu.mem.write_u32(header, original).unwrap();
        rt.cpu.r[0] = 0;
        rt.dispatch(helper("strlen"), layout::STUB_BASE).unwrap();
        let (_, dump) = rt.debug_heap_corruption_dump().unwrap();
        assert_eq!(&dump[offset..offset + 4], &damaged.to_le_bytes());
        let report = rt.debug_report().unwrap();
        assert!(
            report.contains("heap_first_bad phase=after_hle"),
            "{report}"
        );
        assert!(report.contains("lr=0x10005001"), "{report}");
        assert!(report.len() < 16384);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn heap_trace_distinguishes_damage_between_host_calls_without_changing_the_backend() {
        let mut rt = Runtime::new();
        rt.cpu.enable_jit();
        let backend = rt.cpu.backend_name();
        rt.debug_heap = Some(HeapTrace::default());
        rt.cpu.steps = 11;
        rt.cpu.r[0] = 32;
        let block = rt.dispatch(helper("malloc"), layout::STUB_BASE).unwrap();
        let original = rt.cpu.mem.read_u32(block - crate::heap::NODE).unwrap();
        rt.cpu
            .mem
            .corrupt_node_header(block - crate::heap::NODE, 0x2222_2222);
        rt.cpu.steps = 22;
        rt.cpu.r[0] = 0;
        rt.dispatch(helper("strlen"), layout::STUB_BASE).unwrap();
        let trace = rt.debug_heap.as_ref().unwrap();
        let (bad, _) = trace.first_bad.as_ref().unwrap();
        assert!(!bad.after);
        assert_eq!(bad.checked_steps, 22);
        assert_eq!(trace.last_good.unwrap().checked_steps, 11);
        assert_eq!(rt.cpu.backend_name(), backend);
        rt.cpu.mem.corrupt_node_header(block - crate::heap::NODE, original);
    }

    #[test]
    fn debug_report_is_absent_in_release() {
        let rt = Runtime::new();
        assert_eq!(rt.debug_report().is_some(), cfg!(debug_assertions));
        if !cfg!(debug_assertions) {
            let report = rt.error_with_diagnostics("original error");
            assert!(report.starts_with("original error\n"));
            assert!(report.contains("heap capacity=") && report.contains("gl draws="));
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn debug_report_keeps_entry_arguments_and_a_bounded_recent_history() {
        let mut rt = Runtime::new();
        let backend = rt.cpu.backend_name();
        for n in 1..=40 {
            rt.cpu.r[0] = n;
            rt.cpu.r[14] = 0x1000_2001;
            rt.cpu.steps = n as u64;
            rt.dispatch(helper("malloc"), layout::STUB_BASE).unwrap();
        }
        let calls = rt.hle.calls();
        let last = calls.last().unwrap();
        assert_eq!(last.site.regs[0], 40);
        assert_ne!(last.retval, 40);
        assert_eq!(last.site.regs[14], 0x1000_2001);
        let report = rt.debug_report().unwrap();
        assert!(report.contains("recent_hle=24 total=40"), "{report}");
        assert_eq!(
            report
                .lines()
                .filter(|line| line.starts_with("steps="))
                .count(),
            24
        );
        assert!(report.contains("args=[00000028,"), "{report}");
        assert!(report.len() < 16384);
        assert_eq!(rt.cpu.backend_name(), backend);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn debug_report_keeps_the_innermost_failure_after_callback_register_restore() {
        let mut rt = Runtime::new();
        let entry = layout::MODULE_BASE;
        rt.cpu.mem.map(entry, 4096);
        // A qsort comparator enters memmove with a null destination.
        for (n, word) in [
            0xe3a0_0000,
            0xe3a0_2004,
            crate::hle::SVC_ARM | helper("memmove"),
            0xe12f_ff1e,
        ]
        .into_iter()
        .enumerate()
        {
            rt.cpu.mem.write_u32(entry + n as u32 * 4, word).unwrap();
        }
        let data = rt.cpu.mem.alloc_zeroed(8).unwrap();
        rt.cpu.r[..4].copy_from_slice(&[data, 2, 4, entry]);
        rt.cpu.r[14] = 0x1000_3001;
        let error = rt.dispatch(helper("qsort"), layout::STUB_BASE).unwrap_err();
        rt.cpu.r.fill(0xdead_beef);
        let report = rt.error_with_diagnostics(&error.to_string());
        assert!(report.starts_with(&error.to_string()));
        assert!(
            report.contains("failed_hle=AEEHelperFuncs::memmove"),
            "{report}"
        );
        assert!(
            !report.contains("failed_hle=AEEHelperFuncs::qsort"),
            "{report}"
        );
        assert_eq!(rt.debug_fault_call.unwrap().1.regs[0], 0);
        assert_eq!(rt.debug_fault_call.unwrap().1.regs[2], 4);
        assert!(!report.contains("deadbeef"), "{report}");
    }

    #[cfg(debug_assertions)]
    #[test]
    fn debug_report_keeps_allocation_failure_after_the_heap_recovers() {
        let mut rt = Runtime::new();
        rt.cpu
            .mem
            .set_heap_with_initial(layout::HEAP_BASE, layout::HEAP_BASE + 4096, 4096);
        rt.cpu.r[0] = 8192;
        rt.cpu.r[14] = 0x1000_4001;
        assert_eq!(rt.dispatch(helper("malloc"), layout::STUB_BASE).unwrap(), 0);
        let failure = rt.debug_alloc_failure.as_ref().unwrap();
        assert_eq!(failure.capacity, 4096);
        assert_eq!(failure.site.regs[0], 8192);
        let available = failure.available;
        rt.cpu.r[0] = 128;
        rt.dispatch(helper("malloc"), layout::STUB_BASE).unwrap();
        let report = rt.debug_report().unwrap();
        assert!(report.contains("last_allocation_failure"), "{report}");
        assert!(report.contains("lr=0x10004001 args=[00002000,"), "{report}");
        assert_eq!(
            rt.debug_alloc_failure.as_ref().unwrap().available,
            available
        );
        assert_ne!(rt.cpu.mem.heap_ram_stats().1, available);
    }
}
