//! Optional execution backend: instruction execution is handed to [Rynarmic](https://github.com/AstFast/rynarmic)'s
//! block cache and x64 JIT.
//!
//! The split deliberately keeps "the state still belongs to this `Cpu`, the memory still belongs to
//! that `Mem`":
//!
//! - registers, `pc`, `cpsr`, `spsr` and `steps` stay on [`Cpu`], and the HLE layer goes on reading
//!   and writing `cpu.r[i]` / `cpu.pc` directly — not one line of it changes;
//! - every entry into a slice copies the state **into** Rynarmic and copies it **back** afterwards.
//!   The block cache and the compiled code live on Rynarmic's side and survive across slices, so
//!   translation is paid only the first time a block is met;
//! - memory still belongs to [`Mem`]: the bridge [`Bridge`] holds a single pointer to it, rebound on
//!   each entry (`Mem` is owned by `Runtime`, so its address is not guaranteed to hold still, and
//!   the pointer must not be cached across calls);
//! - `SVC` keeps the interpreter's semantics point for point: when it returns [`Stop::Hle`], `pc`
//!   already points past it and `at` is the `SVC`'s own address, so the HLE layer cannot tell the
//!   two apart.
//!
//! How it is turned on: in a binary built with the `jit` feature the CLI (`--jit` / `--no-jit`) and
//! the GUI library (`library::boot_at`) enable it by default; the library itself reads no
//! environment variable, so tests and embedding callers use [`Cpu::enable_jit`] explicitly. A build
//! without the feature has no such backend.
//!
//! Diagnostic paths (`--trace` / `--break` / watchpoint / `--sample`) do not come through here and
//! still interpret one instruction at a time — those features are "look at every instruction" by
//! construction, the opposite of what a block cache assumes.

use rynarmic::memory::{AccessFault, AccessKind, FastWindow, Memory, MAX_WINDOWS};
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
use rynarmic::backend::wasm::{WasmLayout, WasmRuntime, WasmStop, WasmWindow};
use rynarmic::{Cpsr, Cpu as Core, ExceptionKind};

use super::backend::Backend;
use super::{Cpu, CpuFault, FaultKind, JitArena, Stop, CANCEL_LOOK};
use crate::mem::{Fault as MemFault, Mem, PAGE_SIZE};
use std::sync::atomic::Ordering;

/// Guest registers (r0..r14; `pc` lives separately in `Cpu::pc`).
const REGS: usize = 15;

/// Upper bound on compiled blocks, aligned with Rynarmic's `BLOCK_CACHE_SIZE` (65536 slots).
///
/// Rynarmic's default is 16384, and when the arena fills `lookup_or_translate` does not evict the
/// oldest block — it calls `invalidate_code_cache()` and **throws all of them away**; once the
/// working set passes that number, every following pass recompiles the hot path (permanent
/// thrashing). `benches/jit_frame.rs` measured it: a second pass over 16000 blocks is 7 ms, over
/// 17000 blocks 3.2 s. Raising the limit to the same order as the slot table is what keeps the
/// arena from filling before the table does.
///
/// What it costs now is a share of one fixed reservation: machine code is appended to a single
/// 32 MiB RWX arena at roughly 170 bytes a block, so 65536 blocks are ~11 MiB of it and the pages
/// behind them are committed only as they are written. The ceiling therefore bounds *growth*, not a
/// reservation — which is what makes it a knob worth having (`--jit-arena`, and
/// [`crate::cpu::jit_arena_blocks`] for a pack-sized estimate) and why the default errs high: below
/// the working set every pass pays the recompile, above it a few MiB sit untouched.
pub const ARENA_BLOCKS: usize = 65536;

/// How many new blocks a single turn may compile.
///
/// Compilation happens on the worker's execution thread, so "a new scene needs a few thousand
/// blocks at once" turns into a stall of a few hundred milliseconds: 3000 blocks cost 150–180 ms
/// before the allocator change, and the guest retires not one instruction meanwhile — what the
/// window shows is `FPS -- (busy/quiet …)` with a frozen picture.
///
/// The budget converts **per-block compile cost** into a share of a frame: 192 blocks were ~11 ms
/// (51–59 µs a block at the time), the order of a frame. After executable memory was pooled a block
/// costs **3.9 µs** (`benches/jit_frame.rs`, 13× measured), so the same 192 buys 0.75 ms — the same
/// protection, with three quarters of the frame budget thrown away. 512 blocks are ~2 ms, still an
/// eighth of a frame, and a scene change has 2.7× fewer turns to spread over.
///
/// Blocks over the budget go through the interpreter and are compiled when the next turn refreshes
/// the budget. The price is a few slow frames on first entering a new region (interpreter
/// 55 M instr/s against JIT 900 M); what it buys is that no stall exceeds ~30 ms. `0` turns the
/// budget off and goes back to "compile everything it is handed".
pub const COMPILE_BUDGET_PER_TURN: u32 = 512;

/// The halt trap: `BKPT #0`.
///
/// The interpreter tests `pc == layout::HALT` **before fetching**, so it never sees this
/// instruction; Rynarmic does not know that sentinel, and one slice can run straight past it (the
/// page HALT lives on is mapped, so stepping over it neither faults nor stops) — after which a long
/// slice never returns to a place that checks the PC. Seeding a `BKPT` here hands control back the
/// moment the backend reaches it.
const HALT_TRAP: u32 = 0xE120_0070;

/// Measurement switch for the browser JIT's segmented dispatch path: on by default, off puts the
/// host back on the old per-call [`Backend::run`] path for a same-binary A/B.
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
static WASM_INLINE_HLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

/// Turn the segmented browser path on or off (`setInlineHle` on the Web session).
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
pub fn set_wasm_inline_hle(on: bool) {
    WASM_INLINE_HLE.store(on, Ordering::Relaxed);
}

/// The diagnostic flag is read once at startup: `SVC` is the hot path and `env::var` has no
/// business being there.
fn debug_on() -> bool {
    static FLAG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FLAG.get_or_init(|| std::env::var_os("QUOIN_JIT_DEBUG").is_some())
}

fn slice_cap() -> Option<u64> {
    static CAP: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *CAP.get_or_init(|| {
        std::env::var("QUOIN_JIT_SLICE")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
    })
}

/// Connect [`Mem`] to Rynarmic's `Memory` trait.
///
/// The pointer is rebound by [`Cpu::run_jit`] on every entry into the backend; `Mem`'s own methods
/// take care of the page table, watchpoints and heap exhaustion, so all this layer does is turn an
/// `Err` into "access-fault flag plus detail".
pub struct Bridge {
    mem: *mut Mem,
    slot: Option<*mut u32>,
    last: Option<AccessFault>,
    /// The **frozen** window set: recomputed by `run_jit` only when `window_generation` changes.
    ///
    /// Rynarmic's block linking skips the prologue and jumps into a block body, and every block on
    /// the chain reuses the same primary window base (the `WINDOW` register); in other words the
    /// window set must be byte-identical between two whole-cache invalidations, and a new block may
    /// not use a new layout while old blocks use the old one. So it is cached here instead of being
    /// asked of `Mem::fast_spans()` on every compile — that one grows or reorders each time the
    /// heap crosses a new page, which is exactly where periodic recompilation came from.
    windows: [Option<FastWindow>; MAX_WINDOWS],
}

/// Publish `Mem`'s current fully-mapped spans as the JIT's windows (the substance of
/// `fast_windows`).
///
/// Called once per whole-cache invalidation; the result is fixed for the life of that generation.
fn publish_windows(mem: &Mem) -> [Option<FastWindow>; MAX_WINDOWS] {
    let mut out = [None; MAX_WINDOWS];
    for (slot, (base, page, count)) in mem.fast_spans().iter().enumerate() {
        let len = count * PAGE_SIZE;
        let watched = mem
            .watch
            .iter()
            .any(|&(start, wlen)| start < *base + (len as u32) && *base < start + wlen);
        if watched {
            continue;
        }
        let Some(ptr) = mem.page_ptr(*page) else {
            continue;
        };
        out[slot] = Some(FastWindow {
            ptr: ptr as *mut u8,
            base: *base,
            len,
        });
    }
    out
}

/// Publish the mapped spans as a **shared-memory** WebAssembly layout.
///
/// The host imports the module's own linear memory into the emitted module (the only memory a
/// wasm32 host can share), so every offset here is an absolute address in that memory:
///
/// - a window's `host_offset` is the span's page pointer, exactly the bytes `Mem` holds — compiled
///   loads and stores are the guest's own accesses, with nothing to copy in or out;
/// - the state area is a kernel-owned box at a stable address; the runner reads and writes it
///   through `MemoryWords`, never through a slice from address zero.
///
/// Watchpointed spans are left out: their accesses must reach the Rust callback, so the emitter
/// side-exits on them and the interpreter serves the instruction.
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
fn publish_wasm_layout(mem: &Mem, state_offset: u32) -> WasmLayout {
    let mut windows = [None; MAX_WINDOWS];
    for (slot, &(base, page, pages)) in mem.fast_spans().iter().enumerate() {
        let len = pages * PAGE_SIZE;
        let watched = mem
            .watch
            .iter()
            .any(|&(start, wlen)| start < base + (len as u32) && base < start + wlen);
        if watched {
            continue;
        }
        let Some(ptr) = mem.page_ptr(page) else {
            continue;
        };
        windows[slot] = Some(WasmWindow {
            guest_base: base,
            len: len as u32,
            host_offset: ptr as u32,
            writable: true,
        });
    }
    WasmLayout {
        windows,
        state_offset,
        // Rynarmic reserves 256 bytes of scratch behind the state area for the side-exit record.
        scratch_offset: state_offset + 256,
        // The import is matched against the module's own memory, whose declared initial already
        // covers every offset here; leaving the maximum open matches any host memory.
        min_pages: 1,
        max_pages: None,
    }
}

impl Bridge {
    fn mem(&mut self) -> &mut Mem {
        // SAFETY: the pointer is set to `&mut Cpu::mem` by `Cpu::run_jit` before each entry into
        // the backend, and `Cpu::mem` is not borrowed anywhere else for the whole
        // `run_cached_counted` call.
        unsafe { &mut *self.mem }
    }

    fn raise(&mut self, addr: u32, kind: AccessKind) {
        if let Some(slot) = self.slot {
            // SAFETY: the slot is bound to the backend's own `ArmState::fault` before it executes.
            unsafe { *slot = 1 };
        }
        if self.last.is_none() {
            self.last = Some(AccessFault { addr, kind });
        }
    }
}

impl Memory for Bridge {
    fn read_u8(&mut self, addr: u32) -> u8 {
        match self.mem().read_u8(addr) {
            Ok(value) => value,
            Err(_) => {
                self.raise(addr, AccessKind::Read);
                0
            }
        }
    }

    fn write_u8(&mut self, addr: u32, value: u8) {
        if self.mem().write_u8(addr, value).is_err() {
            self.raise(addr, AccessKind::Write);
        }
    }

    // Halfword and word accesses go through `Mem`'s own implementation: one page-table lookup
    // beats building the value out of four `read_u8` calls by a wide margin.
    fn read_u16(&mut self, addr: u32) -> u16 {
        match self.mem().read_u16(addr) {
            Ok(value) => value as u16,
            Err(_) => {
                self.raise(addr, AccessKind::Read);
                0
            }
        }
    }

    fn read_u32(&mut self, addr: u32) -> u32 {
        match self.mem().read_u32(addr) {
            Ok(value) => value,
            Err(_) => {
                self.raise(addr, AccessKind::Read);
                0
            }
        }
    }

    fn write_u16(&mut self, addr: u32, value: u16) {
        if self.mem().write_u16(addr, value as u32).is_err() {
            self.raise(addr, AccessKind::Write);
        }
    }

    fn write_u32(&mut self, addr: u32, value: u32) {
        if self.mem().write_u32(addr, value).is_err() {
            self.raise(addr, AccessKind::Write);
        }
    }

    // Watchpoints are gated per span: accesses inside a window are inlined and never reach these
    // read/write callbacks, so they leave no `--watch` record. Only spans overlapping an armed range
    // are dropped, and unarmed ones stay inlined — arming one or two bytes should not cost the whole
    // mapping its fast path.
    //
    // What comes back is the copy `run_jit` froze at publish time: the window set may not change
    // between two whole-cache invalidations, or linked blocks reusing the old `WINDOW` base would
    // read the wrong span.
    fn fast_windows(&self) -> [Option<FastWindow>; MAX_WINDOWS] {
        self.windows
    }

    fn set_fault_flag(&mut self, slot: *mut u32) {
        self.slot = Some(slot);
    }

    fn take_fault(&mut self) -> Option<AccessFault> {
        self.last.take()
    }
}

/// One Rynarmic core: the block cache and the compiled code live inside it, surviving slices.
pub struct Jit {
    core: Core<Bridge>,
    /// The `pc` last synchronised out, for diagnostics only.
    last_pc: u32,
    /// The `Mem::window_generation` in force when the windows were last published. The cache is
    /// invalidated and the windows republished only when they can really be stale; mapping a new
    /// page does not advance this generation.
    /// `u64::MAX` is the "not published yet" sentinel, forcing the windows to be set up on the first
    /// entry into the backend.
    window_gen: u64,
    /// The `Mem::map_generation` when the halt sentinel was last confirmed. Loading remaps pages
    /// (which advances `map_generation`), so the sentinel is re-checked whenever pages were added
    /// or removed instead of on every entry into the backend — once per host call on an
    /// SVC-heavy guest. `u64::MAX` forces the first check.
    halt_gen: u64,
    /// How many non-empty spans the last published window set held. Diagnostic: `QUOIN_STATS`
    /// shows it as `win 7`, because "does the stack have a window at all" is invisible once the
    /// window count is truncated — and it decides whether each access on the stack is inlined
    /// (0.79 ns/instruction) or goes back into a Rust callback (1.88 ns/instruction).
    windows: usize,
    /// The WebAssembly backend's host half, when a host installed one. `None` on every platform
    /// that never calls [`Cpu::enable_wasm_jit`] — which is every platform but the browser.
    #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
    wasm: Option<WasmHost>,
    /// Whether this frame may still build regions. Opened once per pump by
    /// [`Backend::begin_frame`] and spent by the first [`Backend::run`] of that frame.
    ///
    /// It starts closed on purpose: the load phase is not a frame, so it compiles nothing.
    #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
    wasm_credit_open: bool,
    /// Region-entry filter for the fallback interpreter, kept across slices and rebuilt only when
    /// the backend's entry set changes (its version moves).
    ///
    /// It used to be a local of `run_wasm_slice`, which meant every 64k-instruction slice that
    /// interpreted anything collected every cached entry out of the backend's hash map and built
    /// a fresh table: an eight-hundred-entry allocation per slice once the warm-up compiled the
    /// guest's loops.
    #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
    wasm_entries: Option<(u64, super::RegionEntries)>,
    /// Next retired-instruction count at which the segmented path polls finished background
    /// compiles. Kept here rather than per segment so the browser host poll keeps the slice cadence
    /// instead of running at every HLE boundary.
    #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
    wasm_poll_at: u64,
}

/// What the kernel keeps on its side of the WebAssembly backend.
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
struct WasmHost {
    /// `ArmState` plus the side-exit scratch slots, at a stable address. The emitted modules
    /// address it by its absolute offset in the shared linear memory, and the runner moves the
    /// state through `MemoryWords`, so this box must outlive every region.
    state: Box<WasmState>,
    /// The layout the installed backend is compiled against. Kept so a generation change can hand
    /// the backend the new windows, and a trap can uninstall it without re-planning.
    layout: WasmLayout,
}

/// The state area the modules and the runner share.
///
/// Page-aligned because the emitted code stores words here with plain `i32.store`s; ArmState and
/// the 256-byte scratch reserve are both far smaller than the page.
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
#[repr(C, align(4096))]
struct WasmState([u8; 4096]);

/// How many new regions one frame may build.
///
/// A region is a whole module: compiling and instantiating one in a browser costs milliseconds,
/// not the microseconds `dynasm` spends per x64 block. A frame therefore ends after a few, and the
/// interpreter carries the guest until the next one adds more — the same trade
/// `COMPILE_BUDGET_PER_TURN` makes on the desktop, with a size the browser can afford. The period
/// is the frame rather than the turn because a frame is also the only place the browser can land
/// the compiles it starts (see [`Backend::begin_frame`]).
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
const WASM_REGIONS_PER_TURN: u32 = 16;

/// Which slice of the demand distribution the browser spends its frame credit on.
///
/// A narrower slice keeps compile slots for entries whose calls actually pay for the per-call
/// host boundary (measured on two real packs with the same binary switch).
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
const WASM_DEMAND_SHARE: usize = 128;

/// Blocks a single compiled region may group.
///
/// Measured at 120 steps after the window fixes (min_hits 128): 16 blocks gave 104 regions /
/// 65.6M compiled instructions and ratio ~0.68 vs the interpreter; 32 blocks grouped 1,363 blocks
/// into 99 regions, cut `region_calls` from ~400k to ~27k and reached ratio ~0.555; 64 blocks added
/// little (ratio ~0.564) while inflating each module. With min_hits 16 the 32-block setting runs
/// ~890 instructions per call and compiles ~91.5% of the guest's retired instructions.
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
const WASM_REGION_BLOCKS: usize = 32;

/// Whether the handback interpreter returns to the backend for a PC sample every
/// [`WASM_SAMPLE_STRIDE`] instructions.
///
/// With handback the backend only observes the PC at `run_wasm` calls, so without sampling the
/// demand counts stay at one per slice and no entry is ever compiled. Sampling feeds those counts
/// and, once the wasm layout actually covers image/stack/heap (see the republish and premap notes
/// in `library.rs`/`cpu/jit.rs`), the compiled regions run long enough to pay for both the sampling
/// and the per-instruction region-entry check: measured below the plain interpreter at 120 steps.
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
const WASM_SAMPLING: bool = true;

/// Instructions the sampled handback interpreter serves between backend calls
/// ([`WASM_SAMPLING`]). Prime so the sample points do not alias with power-of-two loop lengths.
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
const WASM_SAMPLE_STRIDE: u64 = 1021;

/// Minimum requests before the browser compiles an entry at all.
///
/// With [`WASM_SAMPLING`] one request arrives per sample that lands on the entry (roughly one per
/// `stride` executed instructions), so this floor is in samples. Measured at 120 steps with the
/// fixed window set and 32-block regions: 64 → 155 regions / 74.2M compiled instructions / ratio
/// ~0.503; 32 → 134 regions / 75.1M / ~0.493; 16 → 195 regions / 93.0M (~91.5% of retired
/// instructions), 104k region calls (~890 instructions/call) and ratio ~0.364; 8 → 210 regions but
/// 208k region calls (smaller fragments) and ~0.442. Sixteen is the sweet spot here.
#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
const WASM_DEMAND_MIN_HITS: u16 = 16;

// Move safety: `Bridge::mem` is set only in `run_jit` and read only during
// `run_cached_counted`; the pointer can go stale when `Cpu` is moved, but every entry into the
// backend rebinds it and it is never dereferenced while stale. `Bridge::slot` points at the
// backend's own `ArmState::fault` and is rebound by Rynarmic before each execution, for the same
// reason.
// `Cpu` as a whole is moved into the session worker thread (`thread::spawn` in `session.rs`), and only that
// thread touches it afterwards.
unsafe impl Send for Jit {}

impl std::fmt::Debug for Jit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Jit {{ last_pc: {:#010x} }}", self.last_pc)
    }
}

impl Jit {
    fn new() -> Self {
        let mut core = Core::new(Bridge {
            mem: std::ptr::null_mut(),
            slot: None,
            last: None,
            windows: [None; MAX_WINDOWS],
        });
        // Raising the limit has to happen before any block is compiled: `set_jit_arena_limit`
        // clears the block cache. This core was just built, so its cache is empty and the call has
        // no side effect beyond replacing the default budget.
        core.set_jit_arena_limit(ARENA_BLOCKS);
        // Diagnostic switch: `QUOIN_JIT_INTERP=1` restricts this backend to Rynarmic's own
        // interpreter, which is how "the adapter's state sync is wrong" is told apart from "the
        // generated code is wrong".
        if std::env::var_os("QUOIN_JIT_INTERP").is_some() {
            core.set_jit_enabled(false);
        }
        Self {
            core,
            last_pc: 0,
            window_gen: u64::MAX,
            halt_gen: u64::MAX,
            windows: 0,
            #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
            wasm: None,
            #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
            wasm_credit_open: false,
            #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
            wasm_entries: None,
            #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
            wasm_poll_at: 0,
        }
    }

    /// Build the backend with a WebAssembly runtime installed: the browser's path.
    ///
    /// The runtime owns the region memory and the kernel seeds it from `Mem` around every call; a
    /// window-generation change republishes the layout, which drops the regions whose offsets are
    /// baked in, and keeps the same runtime.
    #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
    fn with_wasm(factory: fn() -> Box<dyn WasmRuntime>, mem: &Mem) -> Self {
        let mut jit = Self::new();
        // The core's `jit_enabled` gates its native x86-64 block compiler. A wasm32 host never
        // has that backend, and leaving it on made every interpreted block spend a unit of the
        // shared compile quota trying the off-target placeholder compile, starving wasm regions.
        jit.core.set_jit_enabled(false);
        let state = Box::new(WasmState([0u8; 4096]));
        let layout = publish_wasm_layout(mem, state.0.as_ptr() as u32);
        jit.core.set_wasm_runtime(Some((factory)()), layout);
        // Blocks without a compiled region are handed back to this CPU's own interpreter
        // (`RegionEntries` + `run_interpreter_until`) instead of the crate's slower fallback.
        jit.core.set_wasm_handback(true);
        // A shared-memory host has no per-region RAM — a region is compiled code only — so the
        // cache is sized for the working set: every eviction costs a synchronous module compile in
        // the worker, and that compile is what delays the next frame (and its audio pull).
        if let Some(backend) = jit.core.wasm_backend_mut() {
            backend.set_cache_limits(512, 256);
            // The frame's credit is scarce: spend it only on entries that keep asking, not on
            // every first-sighting. `set_wasm_demand(false, _)` still selects OnEntry for A/B.
            backend.set_compile_policy(rynarmic::backend::wasm::CompilePolicy::Demand);
            backend.set_demand_share(WASM_DEMAND_SHARE);
            backend.set_demand_min_hits(WASM_DEMAND_MIN_HITS);
            backend.set_max_region_blocks(WASM_REGION_BLOCKS);
        }
        // Do NOT stamp `window_gen` with the generation at installation time here: this hook runs
        // before `RT::load` maps the module image and the stack, and `Mem::map` deliberately does
        // not advance `window_generation`. Publishing now froze a layout with neither the image
        // (hot PC-relative literal loads) nor the stack (every push/pop) in a window, so nearly
        // every compiled call side-exited after a few instructions. Leave `window_gen` at its
        // sentinel; the first `Backend::run` (which happens after the load, at AEEMod_Load) sees
        // the generation mismatch, republishes the complete layout and drops the empty early
        // backend state before any region exists.
        jit.wasm = Some(WasmHost { state, layout });
        jit
    }

    /// Drive one slice through the WebAssembly backend, falling back to one interpreted instruction
    /// per side exit. Returns the instructions the modules retired this slice and a terminal stop,
    /// if any. They are already on `cpu.steps`: the host charges virtual time from that total at
    /// every host call, so a count that only arrived when the slice ended would make each call
    /// inside it look like a whole slice of work (see the note where the module returns).
    ///
    /// The host is a shared-memory one: the emitted modules import the machine's own linear memory
    /// and the published windows point straight at `Mem`'s pages, so there is nothing to seed or
    /// flush — the guest's writes are the modules' writes.
    #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
    fn run_wasm_slice(&mut self, cpu: &mut Cpu, budget: u64) -> (u64, Option<Stop>) {
        // `done` is what the modules retired; `spent` also counts the instructions interpreted on
        // side exits, so a guest that lives on side exits cannot run past the slice and starve the
        // cancel checkpoint.
        let mut done = 0u64;
        let mut spent = 0u64;
        // Poll finished background compiles once per slice: the inner loop below calls
        // `run_wasm_unpolled` at every sample point, and polling the host runtime there crossed
        // into JavaScript once per pending ticket per sample.
        self.core.wasm_poll_pending();
        // The region-entry filter lives on `self` (see `Jit::wasm_entries`), so a slice that
        // interprets blocks does not rebuild the table unless the backend's entry set moved.
        while spent < budget {
            {
                let core = &mut self.core;
                core.state.set_pc(cpu.pc);
                core.state.cpsr = Cpsr::from_bits(cpu.cpsr);
                core.state.r[..REGS].copy_from_slice(&cpu.r);
            }
            let run = self.core.run_wasm_unpolled(budget - spent);
            // Charged before this function can leave, which is what the guest's own clock depends
            // on: a module that raises `SVC` comes back here with the few instructions it ran, and
            // the host asks `GetTimeMS` two instructions later — the answer has to count exactly
            // those. Adding the slice's total once at the end made every host call inside the slice
            // look like a slice's worth of execution, so a guest polling for its next frame saw
            // time jump in 65k-instruction steps and waited several times as long as it meant to.
            cpu.steps = cpu.steps.saturating_add(run.executed);
            {
                let core = &self.core;
                cpu.r.copy_from_slice(&core.state.r[..REGS]);
                cpu.pc = core.state.pc();
                cpu.cpsr = core.state.cpsr.bits();
            }
            self.last_pc = cpu.pc;
            done = done.saturating_add(run.executed);
            spent = spent.saturating_add(run.executed);
            match run.stop {
                WasmStop::Budget | WasmStop::CompileBudget => {
                    if run.executed == 0 {
                        break;
                    }
                }
                WasmStop::SideExit(_) => {
                    // The record leaves the guest on the access's instruction with the state it had
                    // before the instruction; interpreting that one instruction reproduces the
                    // handler's effect (a device access, a watchpoint record) or the exact partial
                    // effects of a faulting multi-register transfer.
                    spent = spent.saturating_add(1);
                    match cpu.run_interpreter(1) {
                        Stop::Budget { .. } => {}
                        other => return (done, Some(other)),
                    }
                }
                WasmStop::Fallback => {
                    // No compiled region at this PC: serve blocks on this CPU's own interpreter
                    // (roughly twice the crate fallback's speed) until the PC enters a cached
                    // region entry, the next sample point comes round, or the slice budget ends.
                    // Sampling matters: the backend only sees a PC when `run_wasm` is called, so
                    // returning every `WASM_SAMPLE_STRIDE` instructions feeds the demand counts
                    // that decide which single-block regions the frame then compiles.
                    let version = self.core.wasm_region_version();
                    if self
                        .wasm_entries
                        .as_ref()
                        .is_none_or(|(seen, _)| *seen != version)
                    {
                        let list = self.core.wasm_region_entries();
                        self.wasm_entries = Some((version, super::RegionEntries::new(&list)));
                    }
                    let filter = &self.wasm_entries.as_ref().expect("just filled").1;
                    let slice = if WASM_SAMPLING {
                        (budget - spent).min(WASM_SAMPLE_STRIDE)
                    } else {
                        budget - spent
                    };
                    let before = cpu.steps;
                    let stop = if filter.is_empty() {
                        cpu.run_interpreter(slice)
                    } else {
                        cpu.run_interpreter_until(slice, filter)
                    };
                    let took = cpu.steps.saturating_sub(before);
                    done = done.saturating_add(took);
                    spent = spent.saturating_add(took);
                    match stop {
                        Stop::Budget { .. } => {
                            if took == 0 {
                                break;
                            }
                        }
                        other => return (done, Some(other)),
                    }
                }
                WasmStop::Raised(kind) => return (done, Some(stop_from_exception(cpu, kind))),
                WasmStop::Exception => {
                    return (done, run.exception.map(|kind| stop_from_exception(cpu, kind)));
                }
                WasmStop::EngineTrap | WasmStop::NotInstalled => {
                    // The engine refused or trapped: hand the rest of the turn to the interpreter
                    // and leave the wasm backend uninstalled from here on.
                    let layout = self.wasm.as_ref().map_or_else(WasmLayout::default, |h| h.layout);
                    self.core.set_wasm_runtime(None, layout);
                    self.wasm = None;
                    self.wasm_entries = None;
                    let stop = cpu.run_interpreter(budget - spent);
                    return match stop {
                        Stop::Budget { .. } => (done, None),
                        other => (done, Some(other)),
                    };
                }
            }
        }
        (done, None)
    }
}

impl Cpu {
    /// Turn the translating backend on. The silent `run`/`run_quiet` paths are executed by Rynarmic
    /// from here on.
    ///
    /// Diagnostic paths (trace / breakpoint / watchpoint / sample) still interpret one instruction
    /// at a time, because those features start from the premise that every instruction is seen.
    /// Idempotent: a machine already carrying a translating backend keeps it, which is the rule the
    /// old `if self.jit.is_none()` had — it means "do not rebuild a warm block cache".
    pub fn enable_jit(&mut self) {
        if !self.jit_enabled() {
            self.backend = Some(Box::new(Jit::new()));
        }
    }

    /// Install the WebAssembly backend with a host-supplied engine, replacing whatever backend was
    /// installed. Call [`Cpu::enable_jit`] first if the machine must keep its warm block cache;
    /// this constructs a fresh backend because the runtime is a function of the current memory map.
    ///
    /// The host's engine (`factory`) names its own linear memory — in the browser that is the
    /// module's own memory — and the kernel publishes [`crate::Mem`]'s mapped spans as the windows
    /// the emitted code may inline. Anything outside them side-exits and is interpreted.
    #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
    pub fn enable_wasm_jit(&mut self, factory: fn() -> Box<dyn crate::wasm::WasmRuntime>) {
        self.backend = Some(Box::new(Jit::with_wasm(factory, &self.mem)));
    }

    /// Turn the translating backend off (back to the plain interpreter), for same-machine A/B.
    pub fn disable_jit(&mut self) {
        self.backend = Some(Box::new(super::backend::Interpreter));
    }

    /// Whether instructions are currently being translated.
    ///
    /// Asked of the backend rather than matched against a name, so a second translating backend
    /// answers without this function learning about it.
    pub fn jit_enabled(&self) -> bool {
        self.backend.as_ref().is_some_and(|b| b.translating())
    }

    /// Set the compiled-code ceiling directly, for a caller that already computed it.
    pub fn set_jit_arena_limit(&mut self, limit: usize) {
        if let Some(backend) = self.backend.as_mut() {
            backend.set_arena_limit(limit);
        }
    }
}

impl Jit {
    /// Make sure the halt sentinel really carries a `BKPT`.
    ///
    /// Written only when the word is wrong: the load path can map this page again
    /// (`load_library`), so every entry into the backend confirms it, at the price of one read and
    /// a compare.
    fn install_halt_trap(&mut self, cpu: &mut Cpu) {
        let gen = cpu.mem.map_generation();
        if gen == self.halt_gen {
            return;
        }
        self.halt_gen = gen;
        let halt = crate::layout::HALT;
        if cpu.mem.read_u32(halt).ok() != Some(HALT_TRAP) {
            let _ = cpu.mem.write_u32(halt, HALT_TRAP);
        }
    }
}

#[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
impl Jit {
    /// Refresh the fallback interpreter's region-entry filter when the backend's entry set moved.
    fn refresh_wasm_entries(&mut self) {
        let version = self.core.wasm_region_version();
        let stale = match &self.wasm_entries {
            Some((seen, _)) => *seen != version,
            None => true,
        };
        if stale {
            let list = self.core.wasm_region_entries();
            self.wasm_entries = Some((version, super::RegionEntries::new(&list)));
        }
    }

    /// One host-driven segment of the browser JIT.
    ///
    /// The fallback interpreter runs directly on `cpu`'s live state. When an inline HLE dispatch
    /// returns to the guest, the entry PC is fed to the backend's demand table directly
    /// (`wasm_observe`) instead of mirroring registers; the state is copied into the backend only
    /// for a full probe or a compiled-region call. A `Stop::Hle` returns to the host with the same
    /// register/branch state the old exit through [`Backend::run`] produced, so the host can call
    /// `Runtime::dispatch` and resume this loop without repeating the backend entry checks.
    ///
    /// The demand probe starts a fresh sampling window at every HLE boundary, matching the window
    /// the old per-call `run_wasm_slice` reset after its own probe there.
    fn run_wasm_segment_inner(
        &mut self,
        cpu: &mut Cpu,
        budget: u64,
        seg: &mut super::WasmSegment,
    ) -> Stop {
        if self.wasm.is_none() || !WASM_INLINE_HLE.load(Ordering::Relaxed) {
            return Backend::run(self, cpu, budget);
        }
        let limit = cpu.steps.saturating_add(budget);
        // The halt trap: confirmed on every entry (loading remaps pages), one read and a compare.
        self.install_halt_trap(cpu);
        // Same frame-credit rule as `Backend::run`: only the first entry into the backend in a
        // frame opens the credit; a later one must keep what remains of the frame's quota.
        if self.wasm_credit_open {
            self.wasm_credit_open = false;
            self.core.set_compile_budget(Some(WASM_REGIONS_PER_TURN));
        } else if self.core.compile_budget().is_none() {
            self.core.set_compile_budget(Some(0));
        }
        // The window set is republished only when the invalidation generation changes.
        let gen = cpu.mem.window_generation();
        if gen != self.window_gen {
            self.core.invalidate_code_cache();
            let published = publish_windows(&cpu.mem);
            self.windows = published.iter().filter(|w| w.is_some()).count();
            self.core.memory.windows = published;
            self.window_gen = gen;
            if let Some(host) = self.wasm.as_mut() {
                let layout = publish_wasm_layout(&cpu.mem, host.state.0.as_ptr() as u32);
                host.layout = layout;
                if let Some(backend) = self.core.wasm_backend_mut() {
                    backend.set_layout(layout);
                }
            }
        }
        {
            let mem_ptr: *mut Mem = &mut cpu.mem;
            self.core.memory.mem = mem_ptr;
        }
        let mut observe_entry = seg.interp_left > 0;
        loop {
            if cpu.pc == crate::layout::HALT {
                return Stop::Halted { addr: cpu.pc };
            }
            if cpu.steps >= limit {
                return Stop::Budget { steps: cpu.steps };
            }
            cpu.checkpoint_progress();
            if cpu.steps >= cpu.cancel_at {
                match &cpu.cancel {
                    Some(flag) if flag.load(Ordering::Relaxed) => {
                        return Stop::Cancelled { pc: cpu.pc }
                    }
                    Some(_) => cpu.cancel_at = cpu.steps.saturating_add(CANCEL_LOOK),
                    None => cpu.cancel_at = u64::MAX,
                }
            }
            if observe_entry {
                observe_entry = false;
                // A dispatch returned the guest while the interpreter still had sample budget
                // left. Count the demand for the return PC without mirroring state; a compiled
                // region there forces a full probe, otherwise the old per-HLE probe's fresh
                // sampling window starts over from here.
                if self.core.wasm_observe(cpu.pc, cpu.thumb()) {
                    seg.interp_left = 0;
                } else {
                    let left = limit.saturating_sub(cpu.steps);
                    seg.interp_left = if WASM_SAMPLING {
                        left.min(WASM_SAMPLE_STRIDE)
                    } else {
                        left
                    };
                }
            }
            if seg.interp_left == 0 {
                // Poll finished background compiles on the slice cadence, not once per HLE.
                if cpu.steps >= self.wasm_poll_at {
                    self.core.wasm_poll_pending();
                    self.wasm_poll_at = cpu.steps.saturating_add(CANCEL_LOOK);
                }
                {
                    let core = &mut self.core;
                    core.state.set_pc(cpu.pc);
                    core.state.cpsr = Cpsr::from_bits(cpu.cpsr);
                    core.state.r[..REGS].copy_from_slice(&cpu.r);
                }
                // Cap one backend call at the same slice length the turn-at-a-time path used, so
                // polling, cancel/progress checkpoints and JS responsiveness keep their cadence
                // even when the guest chains compiled regions across the whole turn budget.
                let mut slice = limit.saturating_sub(cpu.steps).min(CANCEL_LOOK);
                if let Some(n) = slice_cap() {
                    slice = slice.min(n);
                }
                let run = self.core.run_wasm_unpolled(slice);
                cpu.steps = cpu.steps.saturating_add(run.executed);
                {
                    let core = &self.core;
                    cpu.r.copy_from_slice(&core.state.r[..REGS]);
                    cpu.pc = core.state.pc();
                    cpu.cpsr = core.state.cpsr.bits();
                }
                self.last_pc = cpu.pc;
                match run.stop {
                    WasmStop::Budget | WasmStop::CompileBudget => {
                        if run.executed == 0 {
                            return Stop::Budget { steps: cpu.steps };
                        }
                    }
                    WasmStop::SideExit(_) => match cpu.run_interpreter(1) {
                        Stop::Budget { .. } => {}
                        other => return other,
                    },
                    WasmStop::Fallback => {
                        let left = limit.saturating_sub(cpu.steps);
                        seg.interp_left = if WASM_SAMPLING {
                            left.min(WASM_SAMPLE_STRIDE)
                        } else {
                            left
                        };
                    }
                    WasmStop::Raised(kind) => return stop_from_exception(cpu, kind),
                    WasmStop::Exception => {
                        if let Some(kind) = run.exception {
                            return stop_from_exception(cpu, kind);
                        }
                        if run.executed == 0 {
                            return Stop::Budget { steps: cpu.steps };
                        }
                    }
                    WasmStop::EngineTrap | WasmStop::NotInstalled => {
                        let layout = self
                            .wasm
                            .as_ref()
                            .map_or_else(WasmLayout::default, |h| h.layout);
                        self.core.set_wasm_runtime(None, layout);
                        self.wasm = None;
                        self.wasm_entries = None;
                        let stop = cpu.run_interpreter(limit - cpu.steps);
                        return match stop {
                            Stop::Budget { .. } => Stop::Budget { steps: cpu.steps },
                            other => other,
                        };
                    }
                }
                continue;
            }
            // Fallback interpreter: operates on `cpu` directly, with no state mirror.
            self.refresh_wasm_entries();
            let left = limit.saturating_sub(cpu.steps);
            let slice = seg.interp_left.min(left);
            let filter = &self.wasm_entries.as_ref().expect("just filled").1;
            let before = cpu.steps;
            let stop = if filter.is_empty() {
                cpu.run_interpreter(slice)
            } else {
                cpu.run_interpreter_until(slice, filter)
            };
            let took = cpu.steps.saturating_sub(before);
            seg.interp_left = seg.interp_left.saturating_sub(took);
            match stop {
                Stop::Budget { .. } => {
                    if took == 0 {
                        return Stop::Budget { steps: cpu.steps };
                    }
                    if took < slice {
                        // Stopped at a compiled region entry before the sample window ended: let
                        // the next iteration hand control to the backend.
                        seg.interp_left = 0;
                    }
                }
                other => return other,
            }
        }
    }
}

/// Turn the exception a translating backend raised into the `Stop` the interpreter would return.
///
/// Both paths share this: the x64 backend answers `run_cached_counted` with an `ExceptionKind`, the
/// WebAssembly backend reports the same kinds through `WasmStop::Raised`/`Exception`, and the HLE
/// contract (`pc` past the stub, `at` on the `SVC`, return through `LR`) is the same either way.
fn stop_from_exception(cpu: &mut Cpu, kind: ExceptionKind) -> Stop {
    let thumb = cpu.cpsr & (1 << 5) != 0;
    match kind {
        ExceptionKind::SoftwareInterrupt(id) => {
            // Quoin's HLE IDs require the ARM instruction's 24-bit immediate. Match the
            // interpreter's rejection of Thumb SVC instead of calling a truncated interface ID.
            if thumb {
                return cpu.unimplemented(
                    cpu.pc,
                    0xdf00 | (id & 0xff),
                    "Thumb SVC (too few id bits)",
                );
            }
            // Point for point with the interpreter's `supervisor()`: the stub was called by
            // `BLX`/`BX`, so it **returns from LR like a function** (bit0 carries the interwork
            // state) instead of resuming after the `SVC` — which would be the next stub.
            let at = cpu.pc;
            cpu.hle_calls += 1;
            let lr = cpu.r[14];
            cpu.branch_to(lr, true);
            if debug_on() {
                eprintln!(
                    "JIT HLE id={id:#x} at={at:#010x} lr={lr:#010x} -> pc={:#010x} steps={}",
                    cpu.pc, cpu.steps
                );
            }
            Stop::Hle { id, at }
        }
        // When the page HALT lives on is unmapped, the fetch fails — and that failure is the halt
        // signal.
        ExceptionKind::AccessFault { addr, kind }
            if addr == crate::layout::HALT && kind == AccessKind::Fetch =>
        {
            Stop::Halted {
                addr: crate::layout::HALT,
            }
        }
        ExceptionKind::AccessFault { addr, kind } => {
            let pc = cpu.pc;
            Stop::Fault(CpuFault {
                pc,
                thumb,
                kind: match kind {
                    AccessKind::Fetch => FaultKind::UnmappedFetch { addr },
                    _ => FaultKind::Data {
                        addr,
                        reason: MemFault::Unmapped { addr },
                    },
                },
            })
        }
        ExceptionKind::UndefinedInstruction(word) => {
            let pc = cpu.pc;
            Stop::Fault(CpuFault {
                pc,
                thumb,
                kind: FaultKind::Illegal { word },
            })
        }
        ExceptionKind::UnsupportedInstruction(error) => {
            use rynarmic::decoder::DecodeError;
            let kind = match error {
                DecodeError::Undefined(word) => FaultKind::Illegal { word },
                DecodeError::Unsupported { encoding, reason } => FaultKind::Unimplemented {
                    group: reason,
                    word: encoding,
                },
            };
            Stop::Fault(CpuFault { pc: cpu.pc, thumb, kind })
        }
        ExceptionKind::Breakpoint(_) if cpu.pc == crate::layout::HALT => {
            Stop::Halted { addr: cpu.pc }
        }
        other => {
            let pc = cpu.pc;
            Stop::Fault(CpuFault {
                pc,
                thumb,
                kind: FaultKind::Unimplemented {
                    group: match other {
                        ExceptionKind::Breakpoint(_) => "breakpoint",
                        _ => "rynarmic",
                    },
                    word: 0,
                },
            })
        }
    }
}

impl Backend for Jit {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// Execute at most `budget` instructions on the translating backend.
    ///
    /// Point for point with the interpreter loop's contract: a `Stop::Hle` return leaves `pc` on the
    /// next instruction and `at` on the `SVC` itself; `steps` only grows; `cancel` is sampled once
    /// every `CANCEL_LOOK` instructions. A `BKPT` sits at `layout::HALT` so the backend can stop on
    /// the halt sentinel.
    fn run(&mut self, cpu: &mut Cpu, budget: u64) -> Stop {
        let limit = cpu.steps.saturating_add(budget);

        // The halt trap: confirmed on every entry (loading remaps pages), one read and a compare.
        self.install_halt_trap(cpu);

        // A region is a whole module compile, which a browser pays for in milliseconds; the turn
        // therefore builds at most a few and lets the interpreter carry the guest until the next
        // one. The desktop quota (`COMPILE_BUDGET_PER_TURN`) is unrelated to this backend.
        #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
        if self.wasm.is_some() {
            // One frame pays for one turn's compiles, and the frame is the only place a browser can
            // land them (see `Backend::begin_frame`): the first slice of a frame opens the credit,
            // every later slice in the same frame interprets. The load phase never opens it, so a
            // module's own start-up code — which runs once, and runs inside a call that cannot
            // yield, so nothing it compiles can arrive until it is over — is interpreted instead of
            // compiled. That is what turns an eleven-second boot into an interpreted one, and it
            // costs nothing later: the applet's hot code is compiled from its first frame on.
            //
            // `self.wasm` is entered once per run, not once per frame: a pump answers several
            // guest jobs and each one calls back in. Only the first entry of the frame may open
            // the credit; later entries must keep the remainder of the frame's quota instead of
            // overwriting it with zero (that wiped it after the first run's handful of entries,
            // so a frame effectively compiled only those and left every other entry deferred).
            // Outside a frame (the load phase) the budget is `None`; pin it to zero so start-up
            // code is interpreted, matching the rule above.
            if self.wasm_credit_open {
                self.wasm_credit_open = false;
                self.core.set_compile_budget(Some(WASM_REGIONS_PER_TURN));
            } else if self.core.compile_budget().is_none() {
                self.core.set_compile_budget(Some(0));
            }
        }

        // The window set is republished only when the invalidation generation changes; mapping the
        // heap across a new page does not advance it (see `Mem::window_generation`), so once this is
        // set up a long run never invalidates the cache again. On the first entry `window_gen` is
        // the sentinel, so a publish is guaranteed.
        let gen = cpu.mem.window_generation();
        if gen != self.window_gen {
            // The window pointers and bases baked into compiled blocks may be stale, and block
            // linking skips the prologue to reuse the `WINDOW` base the previous block installed:
            // every block on the chain has to share one primary window. So the whole cache is
            // invalidated and the set republished as a unit; a new block cannot change the layout
            // by itself.
            self.core.invalidate_code_cache();
            let published = publish_windows(&cpu.mem);
            self.windows = published.iter().filter(|w| w.is_some()).count();
            self.core.memory.windows = published;
            self.window_gen = gen;
            // A WebAssembly region bakes the same span bases in, so its layout is rebased as a
            // whole too; the state area stays where it is, only the windows move.
            #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
            if let Some(host) = self.wasm.as_mut() {
                let layout = publish_wasm_layout(&cpu.mem, host.state.0.as_ptr() as u32);
                host.layout = layout;
                if let Some(backend) = self.core.wasm_backend_mut() {
                    backend.set_layout(layout);
                }
            }
        }

        // The memory pointer is rebound on every call: `Mem` is owned by `Runtime`, so its address
        // is not guaranteed to hold still.
        {
            let mem_ptr: *mut Mem = &mut cpu.mem;
            self.core.memory.mem = mem_ptr;
        }

        loop {
            // The halt sentinel is tested **before entering the backend**: the interpreter tests it on
            // every fetch, while one slice here runs 65536 instructions — landing on `HALT` and
            // testing afterwards means it has already been executed (HALT is a mapped address, so
            // running past it does not fault).
            if cpu.pc == crate::layout::HALT {
                return Stop::Halted { addr: cpu.pc };
            }
            if cpu.steps >= limit {
                return Stop::Budget { steps: cpu.steps };
            }

            // The cancel flag is sampled every CANCEL_LOOK instructions, the interpreter's rhythm.
            // Progress publication rides the same checkpoint: one slice is exactly CANCEL_LOOK
            // instructions, so every slice hands `steps` to the window and `QUOIN_STATS` and the
            // badge can still answer "is the guest moving" during a long frame.
            cpu.checkpoint_progress();
            if cpu.steps >= cpu.cancel_at {
                match &cpu.cancel {
                    Some(flag) if flag.load(Ordering::Relaxed) => {
                        return Stop::Cancelled { pc: cpu.pc }
                    }
                    Some(_) => cpu.cancel_at = cpu.steps.saturating_add(CANCEL_LOOK),
                    None => cpu.cancel_at = u64::MAX,
                }
            }

            let mut slice = (limit - cpu.steps).min(CANCEL_LOOK).min(u32::MAX as u64);
            // Diagnostic: clamp the slice to N instructions, to see "where did it actually go".
            if let Some(n) = slice_cap() {
                slice = slice.min(n);
            }

            #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
            if self.wasm.is_some() {
                let (executed, stop) = self.run_wasm_slice(cpu, slice);
                // The slice charged its own instructions as each module came back: the host's clock
                // reads `cpu.steps` at every host call, including the ones inside a slice.
                if let Some(stop) = stop {
                    return stop;
                }
                // No progress and no stop cannot be answered again: end the turn rather than spin.
                if executed == 0 {
                    return Stop::Budget { steps: cpu.steps };
                }
                if debug_on() {
                    eprintln!("WASM slice end pc={:#010x} steps={}", cpu.pc, cpu.steps);
                }
                if cpu.pc == crate::layout::HALT {
                    return Stop::Halted { addr: cpu.pc };
                }
                continue;
            }

            // Enter the backend, run one slice, take the state back. `core` borrows this `Jit`; the
            // machine state it reads and writes is `cpu`'s, a different object.
            let (executed, result) = {
                let core = &mut self.core;
                core.state.set_pc(cpu.pc);
                core.state.cpsr = Cpsr::from_bits(cpu.cpsr);
                core.state.r[..REGS].copy_from_slice(&cpu.r);

                let (executed, result) = core.run_cached_counted(slice);

                cpu.r.copy_from_slice(&core.state.r[..REGS]);
                cpu.pc = core.state.pc();
                cpu.cpsr = core.state.cpsr.bits();
                self.last_pc = cpu.pc;
                (executed, result)
            };
            cpu.steps = cpu.steps.saturating_add(executed);

            match result {
                Ok(()) => {
                    if debug_on() {
                        eprintln!("JIT slice end pc={:#010x} steps={}", cpu.pc, cpu.steps);
                    }
                    if cpu.pc == crate::layout::HALT {
                        return Stop::Halted { addr: cpu.pc };
                    }
                }
                Err(kind) => return stop_from_exception(cpu, kind),
            }
        }
    }

    #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
    fn wasm_segment_mode(&self) -> bool {
        self.wasm.is_some() && WASM_INLINE_HLE.load(Ordering::Relaxed)
    }

    #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
    fn run_wasm_segment(
        &mut self,
        cpu: &mut Cpu,
        budget: u64,
        seg: &mut super::WasmSegment,
    ) -> Stop {
        self.run_wasm_segment_inner(cpu, budget, seg)
    }

    fn name(&self) -> &'static str {
        "rynarmic"
    }

    fn translating(&self) -> bool {
        true
    }

    fn cached_blocks(&self) -> Option<usize> {
        Some(self.core.compiled_block_count())
    }

    fn native_jit_status(&self) -> Option<super::backend::NativeJitStatus> {
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        {
            let (capacity, dual_mapped) = self.core.native_code_memory();
            Some(super::backend::NativeJitStatus {
                enabled: self.core.jit_enabled(),
                capacity,
                dual_mapped,
            })
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        None
    }

    fn set_compile_budget(&mut self, budget: Option<u32>) {
        self.core.set_compile_budget(budget);
    }

    /// Opens the frame's compile credit for the browser backend.
    ///
    /// A pump is the one moment a browser gets its thread back, and therefore the only moment a
    /// background compile can land. So the frame, not the slice, is the period this backend
    /// budgets for: one frame builds one turn's worth of regions and interprets the rest, which
    /// keeps every single frame inside the interpreter's own cost instead of paying for a compile
    /// it cannot use yet.
    fn begin_frame(&mut self) {
        #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
        if self.wasm.is_some() {
            self.wasm_credit_open = true;
        }
    }

    fn wasm_counters(&self) -> Option<[u32; 6]> {
        #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
        if let Some(counters) = self.core.wasm_backend().map(|backend| backend.counters()) {
            return Some([
                counters.regions_compiled as u32,
                counters.regions_queued as u32,
                counters.regions_async_ready as u32,
                counters.regions_evicted as u32,
                counters.regions_deferred as u32,
                counters.blocks_compiled as u32,
            ]);
        }
        None
    }

    fn set_wasm_demand(&mut self, demand: bool, share: usize) {
        #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
        if let Some(backend) = self.core.wasm_backend_mut() {
            backend.set_compile_policy(if demand {
                rynarmic::backend::wasm::CompilePolicy::Demand
            } else {
                rynarmic::backend::wasm::CompilePolicy::OnEntry
            });
            if demand {
                backend.set_demand_share(share);
                backend.set_demand_min_hits(WASM_DEMAND_MIN_HITS);
            }
        }
    }

    fn wasm_churn(&self) -> Option<[u32; 6]> {
        #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
        if let Some(counters) = self.core.wasm_backend().map(|backend| backend.counters()) {
            return Some([
                counters.instructions_compiled.min(u32::MAX as u64) as u32,
                counters.region_calls as u32,
                counters.side_exits as u32,
                counters.side_exit_sites as u32,
                counters.regions_evicted as u32,
                counters.regions_deferred as u32,
            ]);
        }
        None
    }

    fn wasm_side_exits(&self) -> Vec<u32> {
        #[cfg(all(feature = "jit-wasm", target_arch = "wasm32"))]
        if let Some(backend) = self.core.wasm_backend() {
            let mut flat = Vec::new();
            for (pc, page, count) in backend.side_exit_sites().into_iter().take(24) {
                flat.extend_from_slice(&[pc, page, count]);
            }
            return flat;
        }
        Vec::new()
    }

    fn default_compile_budget(&self) -> Option<u32> {
        Some(COMPILE_BUDGET_PER_TURN)
    }

    fn size_arena(&mut self, choice: JitArena, code_bytes: u64) -> Option<String> {
        let default = ARENA_BLOCKS;
        // `0` is the documented "no ceiling": the code arena's own fullness is then the only thing
        // that ever flushes the cache.
        let line = match choice {
            JitArena::Blocks(0) => {
                self.core.set_jit_arena_limit(usize::MAX);
                format!(
                    "jit: arena uncapped, the 32 MiB code arena is the only limit (default {default})"
                )
            }
            JitArena::Blocks(n) => {
                self.core.set_jit_arena_limit(n);
                format!("jit: arena {n} blocks, as asked (default {default})")
            }
            JitArena::Auto => {
                let n = super::jit_arena_blocks(code_bytes, default);
                self.core.set_jit_arena_limit(n);
                format!(
                    "jit: arena {n} blocks, sized from {} KiB of module image (default {default})",
                    code_bytes / 1024
                )
            }
        };
        Some(line)
    }

    fn set_arena_limit(&mut self, limit: usize) {
        self.core.set_jit_arena_limit(limit);
    }

    fn windows(&self) -> Option<usize> {
        Some(self.windows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu::{Cpu, JitArena};
    use crate::mem::Mem;

    const CODE_A: u32 = 0x1000_0000;
    const CODE_B: u32 = 0x1000_2000;
    const NEW_PAGE: u32 = 0x1001_0000;

    #[test]
    fn decoder_failure_preserves_the_encoding_and_reason() {
        let mut c=Cpu::new(Mem::new());
        c.pc=CODE_A;
        let stop=stop_from_exception(&mut c,ExceptionKind::UnsupportedInstruction(
            rynarmic::decoder::DecodeError::Unsupported {encoding:0xe12fff20,reason:"BXJ"}
        ));
        assert!(matches!(stop,Stop::Fault(CpuFault {pc:CODE_A,kind:FaultKind::Unimplemented {group:"BXJ",word:0xe12fff20},..})));
    }

    #[test]
    fn thumb_svc_matches_interpreter_without_dispatching_a_truncated_hle_id() {
        let mut states = Vec::new();
        for jit in [false, true] {
            let mut c = Cpu::new(Mem::new());
            c.mem.map(CODE_A, 0x1000);
            // mov r0,#9 ; svc #0x23 -- the preceding instruction must also be preserved.
            c.mem.write_u16(CODE_A, 0x2009).unwrap();
            c.mem.write_u16(CODE_A + 2, 0xdf23).unwrap();
            c.pc = CODE_A;
            c.cpsr |= super::super::FLAG_T;
            c.r[14] = CODE_B | 1;
            if jit {
                c.enable_jit();
            }
            let stop = c.run(32);
            assert!(matches!(
                stop,
                Stop::Fault(CpuFault {
                    kind: FaultKind::Unimplemented {
                        group: "Thumb SVC (too few id bits)",
                        word: 0xdf23,
                    },
                    ..
                })
            ));
            assert_eq!(c.hle_calls, 0);
            states.push((c.r, c.pc, c.cpsr, format!("{stop:?}")));
        }
        assert_eq!(states[0], states[1]);
    }

    /// The translating backend `c` carries, for the assertions that read its published window array.
    fn jit_of(c: &Cpu) -> &Jit {
        c.backend
            .as_ref()
            .and_then(|b| b.as_any().downcast_ref::<Jit>())
            .expect("enable_jit installed the Rynarmic backend")
    }

    /// `FastWindow` has no `PartialEq`, so compare the part that can be compared.
    fn shape(windows: &[Option<FastWindow>; MAX_WINDOWS]) -> [(usize, u32, usize); MAX_WINDOWS] {
        let mut out = [(0usize, 0u32, 0usize); MAX_WINDOWS];
        for (slot, entry) in windows.iter().enumerate() {
            if let Some(w) = entry {
                out[slot] = (w.ptr as usize, w.base, w.len);
            }
        }
        out
    }

    /// The heap maps a page after the windows were published: the layout changed but the window
    /// generation did not, so the JIT may neither republish nor swallow the new page into an old
    /// window. The new page has to fall back to the `Memory` callback and read the real value.
    #[test]
    fn frozen_windows_fall_back_to_callbacks_for_newly_mapped_pages() {
        let mut c = Cpu::new(Mem::new());
        c.mem.map(CODE_A, 0x8000);
        // add r0,r0,#1 ; b .
        for (i, w) in [0xe280_0001u32, 0xeaff_fffe].iter().enumerate() {
            c.mem.write_u32(CODE_A + i as u32 * 4, *w).unwrap();
        }
        // ldr r0,[r1] ; b .
        for (i, w) in [0xe591_0000u32, 0xeaff_fffe].iter().enumerate() {
            c.mem.write_u32(CODE_B + i as u32 * 4, *w).unwrap();
        }
        c.enable_jit();

        // First pass: compile and publish the windows (the first entry's sentinel forces a publish).
        c.pc = CODE_A;
        let _ = c.run(64);
        let published = shape(&jit_of(&c).core.memory.windows);
        assert_ne!(
            published[0],
            (0, 0, 0),
            "a published main window is required"
        );
        assert_eq!(c.mem.window_generation(), 0);

        // The heap maps a new page: the layout generation advances, the window generation must not.
        c.mem.map(NEW_PAGE, 0x1000);
        c.mem.write_u32(NEW_PAGE, 0xdead_beef).unwrap();
        assert!(c.mem.map_generation() > 0);
        assert_eq!(c.mem.window_generation(), 0);

        let (_, base, len) = published[0];
        assert!(
            NEW_PAGE < base || NEW_PAGE >= base + len as u32,
            "the test premise failed: the new page unexpectedly landed in a published window"
        );

        // Second pass: the frozen windows are byte-identical and the new page reads through the callback.
        c.pc = CODE_B;
        c.r[0] = 0;
        c.r[1] = NEW_PAGE;
        let _ = c.run(64);
        assert_eq!(
            shape(&jit_of(&c).core.memory.windows),
            published,
            "mapping a new page must not change the window set: block links reuse the old main window base"
        );
        assert_eq!(
            c.r[0], 0xdead_beef,
            "a page mapped after freezing the windows must read the real value through the callback"
        );
    }

    /// `--compat unmapped-read` is answered inside `Mem::at`, which every guest access reaches, so
    /// the translating backend inherits the switch without a line of its own: an address outside the
    /// published windows falls back to `Bridge`'s callbacks, those call `Mem`, and `Mem` answers
    /// zero. This test pins *the seam*, not the switch — `Bridge` is the one place that could take
    /// the switch back off, by turning "no window covers this address" into a fault of its own.
    ///
    /// The second half is the promise the switch makes: a store to the same address still faults.
    /// That belongs here and not only in `mem.rs`, because compiled code touches a window inline and
    /// no callback runs: a window stretched over an unmapped page would swallow the store silently.
    /// So the window has to end exactly where the mapping ends, under the switch too.
    #[test]
    fn compat_unmapped_read_reaches_the_translating_backend() {
        const FAR: u32 = 0x5000_0000; // mapped by nothing this test builds
        const LDR_R0_R1: u32 = 0xe591_0000;
        const STR_R0_R1: u32 = 0xe581_0000;
        const SPIN: u32 = 0xeaff_fffe;

        let machine = |insn: u32, compat: bool| {
            let mut c = Cpu::new(Mem::new());
            // Two pages, because `Mem::fast_spans` drops a one-page run: "an extra comparison on
            // every access to save one callback does not pay". The window is what this test is
            // about, so it has to exist.
            c.mem.map(CODE_A, 0x2000);
            c.mem.write_u32(CODE_A, insn).unwrap();
            c.mem.write_u32(CODE_A + 4, SPIN).unwrap();
            c.mem.set_compat_read_zero(compat);
            c.pc = CODE_A;
            c.r[0] = 0x1234;
            c.r[1] = FAR;
            c.r[13] = CODE_A + 0x800;
            c.enable_jit();
            c
        };

        // Without the switch: the load is a data abort, the way the interpreter reports it.
        match machine(LDR_R0_R1, false).run(64) {
            Stop::Fault(CpuFault {
                kind: FaultKind::Data { addr, reason },
                ..
            }) => {
                assert_eq!(addr, FAR, "the fault names the address the load read");
                assert_eq!(
                    reason,
                    MemFault::Unmapped { addr: FAR },
                    "and says why: nothing is mapped there"
                );
            }
            other => panic!("expected a data abort from the load, got {other:?}"),
        }

        // With it: the load answers zero and the guest keeps running to the end of the budget.
        let mut loose = machine(LDR_R0_R1, true);
        assert!(
            matches!(loose.run(64), Stop::Budget { .. }),
            "under the switch an unmapped load is not a fault"
        );
        assert_eq!(loose.r[0], 0, "it answers zero, not whatever was in r0");

        // The switch must not be implemented by widening a window. The mapped pages publish
        // exactly `[CODE_A, CODE_A + 0x2000)`, so the address past them still goes through `Mem` —
        // and a store there faults, as the switch promises.
        let published = jit_of(&loose).core.memory.windows;
        let page = published
            .iter()
            .flatten()
            .find(|w| CODE_A >= w.base && CODE_A < w.base + w.len as u32)
            .expect("the mapped pages are published as a window");
        assert_eq!(
            page.base + page.len as u32,
            CODE_A + 0x2000,
            "the window ends where the mapping ends: past it, accesses have to reach `Mem`"
        );
        assert!(
            !published
                .iter()
                .flatten()
                .any(|w| FAR >= w.base && FAR < w.base + w.len as u32),
            "nothing is mapped at {FAR:#010x}, so no window may cover it"
        );

        match machine(STR_R0_R1, true).run(64) {
            Stop::Fault(CpuFault {
                kind: FaultKind::Data { addr, reason },
                ..
            }) => {
                assert_eq!(addr, FAR);
                assert_eq!(reason, MemFault::Unmapped { addr: FAR });
            }
            other => panic!("a store past the map still faults under the switch, got {other:?}"),
        }
    }

    /// With the compile budget clamped to two blocks, almost every block runs into an
    /// `invalidate_code_cache()`. That makes this a deliberate semantic gate: invalidation may force a
    /// retranslation, but it may not make the guest run one instruction fewer or more, nor
    /// materialise a lazy flag into a different cpsr. Compared item by item against the same program
    /// under a wide budget; both sides run hand-written ARM words and touch no HLE, so this stays
    /// inside what §1 allows.
    #[test]
    fn a_tiny_arena_keeps_guest_state_identical_across_full_invalidations() {
        const BASE: u32 = 0x1000_0000;
        // Eight blocks: add r0,r0,#1 / b next, with the last one branching back to BASE.
        let mut words = Vec::new();
        for i in 0..8 {
            words.push(0xe280_0001u32);
            let at = BASE + words.len() as u32 * 4;
            words.push(if i == 7 {
                let delta = (BASE as i64 - (at as i64 + 8)) / 4;
                0xea00_0000 | ((delta as u32) & 0x00ff_ffff)
            } else {
                0xea00_0000
            });
        }

        let build = |arena: Option<usize>| {
            let mut c = Cpu::new(Mem::new());
            c.mem.map(BASE, 0x1000);
            for (i, w) in words.iter().enumerate() {
                c.mem.write_u32(BASE + i as u32 * 4, *w).unwrap();
            }
            c.pc = BASE;
            c.r[0] = 0;
            c.r[13] = 0x1000_2800;
            c.r[14] = BASE;
            c.enable_jit();
            if let Some(n) = arena {
                c.set_jit_arena_limit(n);
            }
            c
        };

        let mut wide = build(None);
        let mut tiny = build(Some(2));
        assert!(matches!(wide.run(500), Stop::Budget { .. }));
        assert!(matches!(tiny.run(500), Stop::Budget { .. }));
        assert_eq!(
            tiny.r, wide.r,
            "a cache invalidation must not rewrite registers"
        );
        assert_eq!(tiny.pc, wide.pc, "a cache invalidation must not rewrite pc");
        assert_eq!(
            tiny.cpsr, wide.cpsr,
            "lazy flag materialisation must be equivalent"
        );
        assert_eq!(
            tiny.steps, wide.steps,
            "invalidation must not swallow or add instructions"
        );
    }

    /// The HUD's JIT line is only as good as this accessor: it must see a real block count, and a
    /// full invalidation must be visible as a drop the session's `observe_jit_blocks` can read.
    #[test]
    fn cached_block_count_is_observable_and_a_flush_drops_it_to_zero() {
        let mut c = Cpu::new(Mem::new());
        c.mem.map(CODE_A, 0x1000);
        for (i, w) in [0xe280_0001u32, 0xeaff_fffe].iter().enumerate() {
            c.mem.write_u32(CODE_A + i as u32 * 4, *w).unwrap();
        }
        c.pc = CODE_A;
        c.r[13] = 0x1000_2800;
        assert_eq!(
            c.jit_cached_blocks(),
            None,
            "the interpreter has no code cache, so there is no reading"
        );
        c.enable_jit();
        assert_eq!(
            c.jit_cached_blocks(),
            Some(0),
            "the cache is empty right after enabling the backend"
        );
        assert!(matches!(c.run(64), Stop::Budget { .. }));
        assert!(
            c.jit_cached_blocks().is_some_and(|n| n > 0),
            "some blocks must have been compiled after running hand-written code"
        );
        // `set_jit_arena_limit` clears the cache; that is the same drop a real arena-full flush makes.
        c.set_jit_arena_limit(2);
        assert_eq!(
            c.jit_cached_blocks(),
            Some(0),
            "a full-table invalidation must be observable, otherwise the HUD's flushes stay at 0"
        );
    }

    /// A turn compiles at most a budget's worth of blocks, and the budget must not change the
    /// guest's result.
    ///
    /// These are the two properties the "scene change hiccups" fix rests on: compilation happens on
    /// the execution thread, so spreading a few thousand blocks over several turns is what turns one
    /// stall of hundreds of milliseconds into a few slightly slower frames. Spread out, the guest
    /// must still reach exactly the same state — the budget decides who gets machine code first, not
    /// which instructions run.
    #[test]
    fn a_compile_budget_bounds_blocks_per_turn_and_keeps_results_identical() {
        const BASE: u32 = 0x1000_0000;
        const BLOCKS: usize = 64;
        const CHUNK: u64 = 400;
        // 64 blocks: `add r0,r0,#1` / `b next`, the last one jumping back to BASE. One lap is 128
        // instructions and visits all 64 blocks once, so a single CHUNK needs 64 compilations — a
        // small budget is bound to cut that short.
        let mut words = Vec::new();
        for i in 0..BLOCKS {
            words.push(0xe280_0001u32);
            let at = BASE + words.len() as u32 * 4;
            words.push(if i + 1 == BLOCKS {
                let delta = (BASE as i64 - (at as i64 + 8)) / 4;
                0xea00_0000 | ((delta as u32) & 0x00ff_ffff)
            } else {
                0xea00_0000
            });
        }

        let build = || {
            let mut c = Cpu::new(Mem::new());
            c.mem.map(BASE, 0x1000);
            for (i, w) in words.iter().enumerate() {
                c.mem.write_u32(BASE + i as u32 * 4, *w).unwrap();
            }
            c.pc = BASE;
            c.r[0] = 0;
            c.r[13] = 0x1000_2800;
            c.r[14] = BASE;
            c.enable_jit();
            c
        };

        let mut tight = build();
        tight.set_jit_compile_budget(Some(8));
        let _ = tight.run(CHUNK);
        let per_turn = tight
            .jit_cached_blocks()
            .expect("the backend must report a reading once enabled");
        assert!(
            per_turn <= 8,
            "the number of blocks compiled in one turn must be capped by the quota: quota 8, actual {per_turn}"
        );

        // Continuing after a refresh must compile more: a denied block cannot become "never compiled".
        tight.set_jit_compile_budget(Some(8));
        let _ = tight.run(CHUNK);
        assert!(
            tight.jit_cached_blocks().unwrap() > per_turn,
            "the next turn must keep compiling the remaining blocks"
        );

        // Same instruction count, same refresh rhythm, only the budget differs: results must match.
        let mut loose = build();
        for _ in 0..2 {
            loose.set_jit_compile_budget(None);
            let _ = loose.run(CHUNK);
        }
        for _ in 2..6 {
            tight.set_jit_compile_budget(Some(8));
            let _ = tight.run(CHUNK);
            loose.set_jit_compile_budget(None);
            let _ = loose.run(CHUNK);
        }
        assert_eq!(tight.r, loose.r, "the quota must not change registers");
        assert_eq!(tight.pc, loose.pc, "the quota must not change pc");
        assert_eq!(tight.cpsr, loose.cpsr, "the quota must not change flags");
        assert_eq!(
            tight.steps, loose.steps,
            "the quota must not swallow or add instructions"
        );
        assert!(
            tight.jit_cached_blocks().unwrap() <= loose.jit_cached_blocks().unwrap(),
            "the quota can only reduce compilation, never increase it"
        );
    }

    /// `--jit-arena` has to reach the ceiling it names, and `auto` has to become a number rather than
    /// a promise: both are read here through the same call the front ends make, and the flush that
    /// proves the backend took it is the documented cost of changing the ceiling.
    #[test]
    fn sizing_the_arena_reaches_the_backend_and_says_what_it_chose() {
        const CODE: u32 = 0x1000_0000;
        let mut c = Cpu::new(Mem::new());
        assert_eq!(
            c.size_jit_arena(JitArena::Auto, 351_152),
            None,
            "no backend means nothing to size, and the caller has nothing to log"
        );

        c.mem.map(CODE, 0x1000);
        for (i, w) in [0xe280_0001u32, 0xeaff_fffe].iter().enumerate() {
            c.mem.write_u32(CODE + i as u32 * 4, *w).unwrap();
        }
        c.pc = CODE;
        c.r[13] = 0x1000_2800;
        c.enable_jit();
        assert!(matches!(c.run(64), Stop::Budget { .. }));
        assert!(c.jit_cached_blocks().is_some_and(|n| n > 0));

        let line = c
            .size_jit_arena(JitArena::Blocks(2), 0)
            .expect("a backend to size");
        assert!(line.contains(" 2 blocks"), "{line}");
        assert_eq!(
            c.jit_cached_blocks(),
            Some(0),
            "changing the ceiling has to reach the block cache, which is what clears it"
        );

        // `auto` reads the image: 157 404 bytes is one block per 4 bytes at most, and the line says
        // both the number and what it was read from — a ceiling nobody can see is a knob nobody can
        // check.
        let line = c.size_jit_arena(JitArena::Auto, 157_404).unwrap();
        assert!(line.contains("39351 blocks"), "{line}");
        assert!(line.contains("153 KiB"), "{line}");
        let line = c.size_jit_arena(JitArena::Blocks(0), 0).unwrap();
        assert!(line.contains("uncapped"), "{line}");
    }
}
