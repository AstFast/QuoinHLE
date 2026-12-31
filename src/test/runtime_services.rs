use super::*;

fn create(rt: &mut Runtime, cls: u32) -> u32 {
    let out = rt.cpu.mem.alloc(4, 4).unwrap();
    let shell = rt.shell;
    assert_eq!(
        call_many(
            rt,
            abi::method_of("IShell", "CreateInstance").unwrap(),
            shell,
            &[cls, out]
        )
        .unwrap(),
        0
    );
    let obj = rt.cpu.mem.read_u32(out).unwrap();
    assert_ne!(obj, 0);
    obj
}

#[test]
fn service_u01_pitch_matches_the_exposed_native_buffer() {
    let mut rt = Runtime::new();
    let dib = rt.display.device_bitmap();
    let surface = rt
        .egl
        .method(
            "eglCreateWindowSurface",
            0,
            &[0, 1, dib, 0],
            &mut rt.cpu.mem,
            &mut rt.display,
        )
        .unwrap();
    let ctx = rt.egl.create_context(&rt.cpu.mem, 0, 0).unwrap();
    assert!(rt.egl.make_current(surface, surface, ctx));
    let out = rt.cpu.mem.alloc(8, 4).unwrap();
    rt.egl
        .color_buffer(
            "GetColorBufferInfo",
            &[0x30c7, out, out + 4],
            &mut rt.cpu.mem,
            &rt.display,
        )
        .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(out + 4).unwrap(), 1);
    assert_eq!(
        rt.cpu.mem.read_u32(out).unwrap() as i32,
        rt.display.device.pitch
    );
}

#[test]
fn service_u02_charset_class_converts_and_advances_buffers() {
    let mut rt = Runtime::new();
    let conv = create(&mut rt, g::AEECLSID_SJISConv);
    let names = rt.cpu.mem.alloc(32, 4).unwrap();
    rt.cpu.mem.write_bytes(names, b"UTF-8\0").unwrap();
    rt.cpu.mem.write_bytes(names + 16, b"UTF-16LE\0").unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("ICharsetConv", "Initialize").unwrap(),
            conv,
            &[names, names + 16, 0]
        )
        .unwrap(),
        0
    );
    let src = rt.cpu.mem.alloc(8, 4).unwrap();
    rt.cpu.mem.write_bytes(src, "A中".as_bytes()).unwrap();
    let dst = rt.cpu.mem.alloc(16, 4).unwrap();
    let p = rt.cpu.mem.alloc(20, 4).unwrap();
    for (i, value) in [src, 4, dst, 16, 7].iter().enumerate() {
        rt.cpu.mem.write_u32(p + i as u32 * 4, *value).unwrap();
    }
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("ICharsetConv", "Convert").unwrap(),
            conv,
            &[p, p + 4, p + 8, p + 12, p + 16]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_bytes(dst, 4).unwrap(), [65, 0, 0x2d, 0x4e]);
    assert_eq!(rt.cpu.mem.read_u32(p).unwrap(), src + 4);
    assert_eq!(rt.cpu.mem.read_u32(p + 4).unwrap(), 0);
    assert_eq!(rt.cpu.mem.read_u32(p + 8).unwrap(), dst + 4);
    assert_eq!(rt.cpu.mem.read_u32(p + 12).unwrap(), 12);
    assert_eq!(rt.cpu.mem.read_u32(p + 16).unwrap(), 9);
}

#[test]
fn service_u03_display_accepts_a_cancelable_enable_notification() {
    let mut rt = Runtime::new();
    let display = new_display(&mut rt);
    let cb = rt.cpu.mem.alloc(28, 4).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IDisplay", "NotifyEnable").unwrap(),
            display,
            &[cb]
        )
        .unwrap(),
        0
    );
    assert_ne!(rt.cpu.mem.read_u32(cb + 8).unwrap(), 0);
}

#[test]
fn service_u04_backlight_round_trips_enabled_state_and_brightness() {
    let mut rt = Runtime::new();
    let backlight = create(&mut rt, g::AEECLSID_BACKLIGHT);
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IBacklight", "Disable").unwrap(),
            backlight,
            &[]
        )
        .unwrap(),
        0
    );
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IBacklight", "IsEnabled").unwrap(),
            backlight,
            &[]
        )
        .unwrap(),
        0
    );
    call_many(
        &mut rt,
        abi::method_of("IBacklight", "Enable").unwrap(),
        backlight,
        &[],
    )
    .unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IBacklight", "IsEnabled").unwrap(),
            backlight,
            &[]
        )
        .unwrap(),
        1
    );
    let out = rt.cpu.mem.alloc(4, 4).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IBacklight", "SetBrightnessLevel").unwrap(),
            backlight,
            &[42]
        )
        .unwrap(),
        0
    );
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IBacklight", "GetBrightnessLevel").unwrap(),
            backlight,
            &[out]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), 42);
}

#[test]
fn service_u05_local_storage_stacks_equal_keys_and_removes_by_entry() {
    let mut rt = Runtime::new();
    let storage = rt
        .hle
        .new_object(
            &mut rt.cpu.mem,
            "ILocalStorage",
            g::AEEIID_LOCALSTORAGE,
            48,
            4,
            &[],
        )
        .unwrap();
    let data = rt.cpu.mem.alloc(36, 4).unwrap();
    for entry in [data, data + 16] {
        assert_eq!(
            call_many(
                &mut rt,
                abi::method_of("ILocalStorage", "Add").unwrap(),
                storage,
                &[17, entry]
            )
            .unwrap(),
            0
        );
    }
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("ILocalStorage", "Get").unwrap(),
            storage,
            &[17, data + 32]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(data + 32).unwrap(), data + 16);
    call_many(
        &mut rt,
        abi::method_of("ILocalStorage", "Remove").unwrap(),
        storage,
        &[data + 16],
    )
    .unwrap();
    call_many(
        &mut rt,
        abi::method_of("ILocalStorage", "Get").unwrap(),
        storage,
        &[17, data + 32],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(data + 32).unwrap(), data);
}

#[test]
fn service_u06_qos_spec_retains_lists_but_getters_borrow_them() {
    let mut rt = Runtime::new();
    let spec = create(&mut rt, g::AEECLSID_QoSSpec);
    let list = create(&mut rt, g::AEECLSID_QOSLIST);
    let out = rt.cpu.mem.alloc(4, 4).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IQoSSpec", "SetRxFlowSpec").unwrap(),
            spec,
            &[list]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(list + 4).unwrap(), 2);
    call_many(
        &mut rt,
        abi::method_of("IQoSSpec", "GetRxFlowSpec").unwrap(),
        spec,
        &[out],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), list);
    assert_eq!(rt.cpu.mem.read_u32(list + 4).unwrap(), 2);
    call_many(
        &mut rt,
        abi::method_of("IQoSSpec", "SetRxFlowSpec").unwrap(),
        spec,
        &[0],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(list + 4).unwrap(), 1);
}

#[test]
fn service_u07_sleep_advances_virtual_time_without_blocking_the_host() {
    let mut rt = Runtime::new();
    rt.clock_ms = 7;
    rt.cpu.r[0] = 100;
    rt.dispatch(helper_slot("sleep"), 0).unwrap();
    assert_eq!(rt.clock_ms, 107);
    rt.cpu.r[0] = 0;
    rt.dispatch(helper_slot("sleep"), 0).unwrap();
    assert_eq!(rt.clock_ms, 107);
}

fn method(rt: &mut Runtime, iface: &str, name: &str, object: u32, args: &[u32]) -> u32 {
    call_many(rt, abi::method_of(iface, name).unwrap(), object, args).unwrap()
}

fn charset(rt: &mut Runtime, from: &str, to: &str, replacement: u32) -> u32 {
    let object = create(rt, g::AEECLSID_SJISConv);
    let names = rt.cpu.mem.alloc(128, 4).unwrap();
    rt.cpu
        .mem
        .write_bytes(names, format!("{from}\0").as_bytes())
        .unwrap();
    rt.cpu
        .mem
        .write_bytes(names + 64, format!("{to}\0").as_bytes())
        .unwrap();
    assert_eq!(
        method(
            rt,
            "ICharsetConv",
            "Initialize",
            object,
            &[names, names + 64, replacement]
        ),
        0
    );
    object
}

fn convert(rt: &mut Runtime, object: u32, input: &[u8], size: u32) -> (u32, Vec<u8>, [u32; 5]) {
    let src = rt.cpu.mem.alloc(input.len().max(1) as u32, 4).unwrap();
    let dst = rt.cpu.mem.alloc(size.max(1), 4).unwrap();
    rt.cpu.mem.write_bytes(src, input).unwrap();
    let p = rt.cpu.mem.alloc(20, 4).unwrap();
    for (i, v) in [src, input.len() as u32, dst, size, 4].iter().enumerate() {
        rt.cpu.mem.write_u32(p + i as u32 * 4, *v).unwrap();
    }
    let result = method(
        rt,
        "ICharsetConv",
        "Convert",
        object,
        &[p, p + 4, p + 8, p + 12, p + 16],
    );
    let values: [u32; 5] = std::array::from_fn(|i| rt.cpu.mem.read_u32(p + i as u32 * 4).unwrap());
    (
        result,
        rt.cpu
            .mem
            .read_bytes(dst, (size - values[3]) as usize)
            .unwrap(),
        [
            values[0] - src,
            values[1],
            values[2] - dst,
            values[3],
            values[4],
        ],
    )
}

fn notify(rt: &mut Runtime, cell: u32) -> u32 {
    let body = arm_callback_counting(rt, cell);
    let pcb = rt.cpu.mem.alloc(28, 4).unwrap();
    rt.cpu.mem.fill(pcb, 28, 0).unwrap();
    rt.cpu.mem.write_u32(pcb + 16, body).unwrap();
    pcb
}

fn storage(rt: &mut Runtime, owner: u32, iid: u32) -> u32 {
    let out = rt.cpu.mem.alloc(4, 4).unwrap();
    assert_eq!(rt.answer_qi(owner, iid, out, &[]).unwrap(), 0);
    rt.cpu.mem.read_u32(out).unwrap()
}

#[test]
fn service_u02_errors_preserve_the_first_unconsumed_character_and_accumulate_count() {
    let mut rt = Runtime::new();
    let conv = charset(&mut rt, "UTF-8", "UTF-16LE", 0);
    for (input, size, error, expected) in [
        (
            &b"A\xe4\xb8\xad"[..],
            3,
            g::AEE_EBUFFERTOOSMALL,
            [1, 3, 2, 1, 5],
        ),
        (
            &b"A\xe4\xb8"[..],
            8,
            g::AEE_EINCOMPLETEITEM,
            [1, 2, 2, 6, 5],
        ),
        (&b"A\xff"[..], 8, g::AEE_EBADITEM, [1, 1, 2, 6, 5]),
        (&b"A\xe0\x80\x80"[..], 8, g::AEE_EBADITEM, [1, 3, 2, 6, 5]),
    ] {
        let (result, bytes, values) = convert(&mut rt, conv, input, size);
        assert_eq!(result, error);
        assert_eq!(bytes, b"A\0");
        assert_eq!(values, expected);
    }
    let conv = charset(&mut rt, "UTF-8", "Shift_JIS", 0xfffd);
    assert_eq!(convert(&mut rt, conv, "😀".as_bytes(), 8).0, g::AEE_ENOSUCH);
    let conv = charset(&mut rt, "UTF-8", "Shift_JIS", b'?' as u32);
    assert_eq!(convert(&mut rt, conv, "😀".as_bytes(), 8).1, b"?");
}

#[test]
fn service_u02_registry_and_unicode_surrogates_use_the_same_converter() {
    let mut rt = Runtime::new();
    let query = rt.cpu.mem.alloc(64, 4).unwrap();
    let shell = rt.shell;
    for text in ["Shift_JIS", "UTF-16HOST>UTF-8", "UTF-8>UCS-2BE"] {
        rt.cpu
            .mem
            .write_bytes(query, format!("{text}\0").as_bytes())
            .unwrap();
        assert_eq!(
            method(
                &mut rt,
                "IShell",
                "GetHandler",
                shell,
                &[g::AEEIID_ICharsetConv, query]
            ),
            g::AEECLSID_SJISConv
        );
    }
    let registry = create(&mut rt, g::AEECLSID_REGISTRY);
    assert_eq!(
        method(
            &mut rt,
            "IRegistry",
            "GetHandler",
            registry,
            &[g::AEEIID_ICharsetConv, query]
        ),
        g::AEECLSID_SJISConv
    );
    let conv = charset(&mut rt, "UTF-16LE", "UTF-8", 0);
    assert_eq!(
        convert(&mut rt, conv, &[0x00, 0xd8], 8).1,
        [0xed, 0xa0, 0x80]
    );
    let conv = charset(&mut rt, "UTF-8", "UTF-32HOST", 0);
    assert_eq!(
        convert(&mut rt, conv, &[0xed, 0xa0, 0x80], 8).1,
        [0, 0xd8, 0, 0]
    );
}

#[test]
fn service_u03_notifications_fire_synchronously_once_and_can_be_cancelled() {
    let mut rt = Runtime::new();
    let cell = rt.cpu.mem.alloc(8, 4).unwrap();
    let display = new_display(&mut rt);
    let pcb = notify(&mut rt, cell);
    method(&mut rt, "IDisplay", "NotifyEnable", display, &[pcb]);
    rt.set_display_enabled(false).unwrap();
    assert_eq!(
        rt.cpu.mem.read_u32(cell).unwrap(),
        1,
        "notification completes before the state change returns"
    );
    assert_eq!(rt.cpu.mem.read_u32(pcb + 8).unwrap(), 0);
    assert_eq!(rt.cpu.mem.read_u32(pcb + 12).unwrap(), 0);
    assert_eq!(method(&mut rt, "IDisplay", "IsEnabled", display, &[]), 0);
    rt.set_display_enabled(true).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(cell).unwrap(), 1);
    for _ in 0..2 {
        method(&mut rt, "IDisplay", "NotifyEnable", display, &[pcb]);
    }
    let cancel = rt.cpu.mem.read_u32(pcb + 8).unwrap();
    rt.call_guest(cancel, &[pcb]).unwrap();
    rt.set_display_enabled(false).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(cell).unwrap(), 1);
    method(&mut rt, "IDisplay", "NotifyEnable", display, &[pcb]);
    rt.sys_cb_cancel_all(0).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(pcb + 8).unwrap(), 0);
}

#[test]
fn service_u04_old_and_new_info_sizes_and_contrast_slots_are_distinct() {
    for legacy in [false, true] {
        let mut rt = Runtime::new();
        if legacy {
            rt.device.service_spec = crate::spec::SpecId::Classic3_1;
        }
        let obj = create(&mut rt, g::AEECLSID_BACKLIGHT);
        let out = rt.cpu.mem.alloc(36, 4).unwrap();
        rt.cpu.mem.fill(out, 36, 0xa5).unwrap();
        assert_eq!(
            method(&mut rt, "IBacklight", "GetBacklightInfo", obj, &[out]),
            0
        );
        let size = if legacy { 32 } else { 20 };
        assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), size);
        assert_eq!(rt.cpu.mem.read_u32(out + size).unwrap(), 0xa5a5a5a5);
        assert_eq!(
            method(&mut rt, "IBacklight", "SetBrightnessLevel", obj, &[101]),
            g::AEE_EBADPARM
        );
        if legacy {
            let vt = rt.cpu.mem.read_u32(obj).unwrap();
            let set = rt.cpu.mem.read_u32(vt + 40).unwrap();
            let get = rt.cpu.mem.read_u32(vt + 36).unwrap();
            assert_eq!(rt.call_guest(set, &[obj, 23]).unwrap(), 0);
            assert_eq!(rt.call_guest(get, &[obj, out]).unwrap(), 0);
            assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), 23);
        }
        method(&mut rt, "IBacklight", "SetBrightnessLevel", obj, &[37]);
        method(&mut rt, "IBacklight", "Release", obj, &[]);
        let again = create(&mut rt, g::AEECLSID_BACKLIGHT);
        method(&mut rt, "IBacklight", "GetBrightnessLevel", again, &[out]);
        assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), 37);
    }
}

#[test]
fn service_u05_query_scopes_legacy_raw_values_and_modern_entries_independently() {
    let mut rt = Runtime::new();
    let owner = rt.shell;
    let old = storage(&mut rt, owner, super::super::services::LEGACY_LOCAL_IID);
    let modern = storage(&mut rt, owner, g::AEEIID_LOCALSTORAGE);
    let data = rt.cpu.mem.alloc(20, 4).unwrap();
    rt.cpu.mem.fill(data, 20, 0x6a).unwrap();
    let vtable = rt.cpu.mem.read_u32(old).unwrap();
    let set = rt.cpu.mem.read_u32(vtable + 24).unwrap();
    let clear = rt.cpu.mem.read_u32(vtable + 28).unwrap();
    assert_eq!(rt.call_guest(set, &[old, 5, data]).unwrap(), 0);
    assert_eq!(
        rt.cpu.mem.read_bytes(data, 16).unwrap(),
        [0x6a; 16],
        "legacy values are opaque pointers"
    );
    assert_eq!(
        method(&mut rt, "ILocalStorage", "Get", old, &[5, data + 16]),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(data + 16).unwrap(), data);
    assert_eq!(
        method(&mut rt, "ILocalStorage", "Get", modern, &[5, data + 16]),
        g::AEE_ENOSUCH
    );
    assert_eq!(
        method(&mut rt, "ILocalStorage", "Add", modern, &[5, data]),
        0
    );
    assert_eq!(
        method(&mut rt, "ILocalStorage", "Add", modern, &[5, data]),
        g::AEE_EALREADY
    );
    rt.call_guest(clear, &[old, 5]).unwrap();
    assert_eq!(
        method(&mut rt, "ILocalStorage", "Get", old, &[5, data + 16]),
        g::AEE_ENOSUCH
    );
    assert_eq!(
        method(&mut rt, "ILocalStorage", "Get", modern, &[5, data + 16]),
        0
    );
    let other = create(&mut rt, g::AEECLSID_QoSSpec);
    let isolated = storage(&mut rt, other, g::AEEIID_LOCALSTORAGE);
    assert_eq!(
        method(&mut rt, "ILocalStorage", "Get", isolated, &[5, data + 16]),
        g::AEE_ENOSUCH
    );
    assert_eq!(
        method(&mut rt, "ILocalStorage", "Add", isolated, &[5, data]),
        g::AEE_EALREADY,
        "an entry cannot belong to two lists"
    );
}

#[test]
fn service_u06_last_release_releases_all_four_lists_and_old_extfunc_is_at_slot_twelve() {
    for legacy in [false, true] {
        let mut rt = Runtime::new();
        if legacy {
            rt.device.service_spec = crate::spec::SpecId::Classic3_1;
        }
        let spec = create(&mut rt, g::AEECLSID_QoSSpec);
        let list = create(&mut rt, g::AEECLSID_QOSLIST);
        for name in [
            "SetRxFlowSpec",
            "SetTxFlowSpec",
            "SetRxFilterSpec",
            "SetTxFilterSpec",
        ] {
            method(&mut rt, "IQoSSpec", name, spec, &[list]);
            method(&mut rt, "IQoSSpec", name, spec, &[list]);
        }
        assert_eq!(rt.cpu.mem.read_u32(list + 4).unwrap(), 5);
        let vt = rt.cpu.mem.read_u32(spec).unwrap();
        let ext = rt
            .cpu
            .mem
            .read_u32(vt + if legacy { 48 } else { 44 })
            .unwrap();
        assert_eq!(
            rt.call_guest(ext, &[spec, 0, 0]).unwrap(),
            g::AEE_EUNSUPPORTED
        );
        assert_eq!(
            method(&mut rt, "IQoSSpec", "GetRxFlowSpec", spec, &[0]),
            g::AEE_EBADPARM
        );
        assert_eq!(method(&mut rt, "IQoSSpec", "Release", spec, &[]), 0);
        assert_eq!(rt.cpu.mem.read_u32(list + 4).unwrap(), 1);
    }
}

#[test]
fn service_state_survives_a_snapshot() {
    let mut rt = Runtime::new();
    let backlight = create(&mut rt, g::AEECLSID_BACKLIGHT);
    method(
        &mut rt,
        "IBacklight",
        "SetBrightnessLevel",
        backlight,
        &[31],
    );
    let conv = charset(&mut rt, "UTF-8", "UTF-16LE", 0);
    let owner = rt.shell;
    let local = storage(&mut rt, owner, g::AEEIID_LOCALSTORAGE);
    let entry = rt.cpu.mem.alloc(20, 4).unwrap();
    method(&mut rt, "ILocalStorage", "Add", local, &[3, entry]);
    let state = rt.snapshot();
    method(
        &mut rt,
        "IBacklight",
        "SetBrightnessLevel",
        backlight,
        &[92],
    );
    method(&mut rt, "ILocalStorage", "Remove", local, &[entry]);
    rt.restore(&state).unwrap();
    method(
        &mut rt,
        "IBacklight",
        "GetBrightnessLevel",
        backlight,
        &[entry + 16],
    );
    assert_eq!(rt.cpu.mem.read_u32(entry + 16).unwrap(), 31);
    assert_eq!(convert(&mut rt, conv, b"A", 2).1, b"A\0");
    assert_eq!(
        method(&mut rt, "ILocalStorage", "Get", local, &[3, entry + 16]),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(entry + 16).unwrap(), entry);
    assert_eq!(storage(&mut rt, owner, g::AEEIID_LOCALSTORAGE), local);
}

#[test]
fn service_u02_original_shift_jis_mapping_excludes_windows_extensions() {
    let mut rt = Runtime::new();
    let from = charset(&mut rt, "Shift_JIS", "UTF-32LE", 0);
    let to = charset(&mut rt, "UTF-32LE", "Shift_JIS", 0xfffd);
    for (bytes, point) in [
        (&b"\x5c"[..], 0x00a5u32),
        (&b"\x7e"[..], 0x203e),
        (&b"\x81\x5f"[..], 0x005c),
        (&b"\x81\x60"[..], 0x301c),
        (&b"\x81\x61"[..], 0x2016),
        (&b"\x81\x7c"[..], 0x2212),
        (&b"\x81\x91"[..], 0x00a2),
        (&b"\x81\x92"[..], 0x00a3),
        (&b"\x81\xca"[..], 0x00ac),
    ] {
        assert_eq!(convert(&mut rt, from, bytes, 4).1, point.to_le_bytes());
        assert_eq!(convert(&mut rt, to, &point.to_le_bytes(), 2).1, bytes);
    }
    for bytes in [b"\x87\x40", b"\xed\x40", b"\xfa\x40"] {
        assert_eq!(convert(&mut rt, from, bytes, 4).0, g::AEE_EBADITEM);
    }
    for point in [0xff3cu32, 0xff5e, 0x2225, 0xff0d, 0x2460] {
        assert_eq!(
            convert(&mut rt, to, &point.to_le_bytes(), 2).0,
            g::AEE_ENOSUCH
        );
    }
}

#[test]
fn service_u03_suspend_and_resume_order_notifications_around_the_event() {
    let mut rt = Runtime::new();
    let app = fake_module(&mut rt);
    rt.start_app(app.cls, None).unwrap();
    let display = rt.display.default_display();
    let cell = rt.cpu.mem.alloc(4, 4).unwrap();
    // Record the event most recently handled by the applet when the notification runs.
    let body = arm_code(
        &mut rt,
        &[
            0xe59f_000c,
            0xe590_0000,
            0xe59f_1008,
            0xe581_0000,
            0xe12f_ff1e,
            app.log,
            cell,
        ],
    );
    let cb = rt.cpu.mem.alloc(28, 4).unwrap();
    rt.cpu.mem.fill(cb, 28, 0).unwrap();
    rt.cpu.mem.write_u32(cb + 16, body).unwrap();
    method(&mut rt, "IDisplay", "NotifyEnable", display, &[cb]);
    rt.send_event(g::EVT_APP_SUSPEND, 0, 0).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(cell).unwrap(), g::EVT_APP_SUSPEND);
    method(&mut rt, "IDisplay", "NotifyEnable", display, &[cb]);
    rt.send_event(g::EVT_APP_RESUME, 0, 0).unwrap();
    assert_eq!(
        rt.cpu.mem.read_u32(cell).unwrap(),
        g::EVT_APP_SUSPEND,
        "resume notification precedes the resume event"
    );
    assert_eq!(rt.cpu.mem.read_u32(app.log).unwrap(), g::EVT_APP_RESUME);
}

#[test]
fn service_u03_device_destruction_notifies_and_does_not_leave_a_registration() {
    let mut rt = Runtime::new();
    let display = rt
        .hle
        .new_object(
            &mut rt.cpu.mem,
            "IBitmapDev",
            g::AEEIID_IBitmapDev,
            8,
            4,
            &[],
        )
        .unwrap();
    let cell = rt.cpu.mem.alloc(8, 4).unwrap();
    let cb = notify(&mut rt, cell);
    method(&mut rt, "IBitmapDev", "NotifyEnable", display, &[cb]);
    assert_eq!(method(&mut rt, "IBitmapDev", "Release", display, &[]), 0);
    assert_eq!(rt.cpu.mem.read_u32(cell).unwrap(), 1);
    assert_eq!(rt.cpu.mem.read_u32(cb + 8).unwrap(), 0);
    rt.set_display_enabled(false).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(cell).unwrap(), 1);
}

#[test]
fn service_u05_a_worker_waits_for_the_lock_and_resumes_only_after_unlock() {
    let mut rt = Runtime::new();
    let owner = rt.shell;
    let local = storage(&mut rt, owner, g::AEEIID_LOCALSTORAGE);
    let marks = rt.cpu.mem.alloc(4, 4).unwrap();
    let ctx = rt.cpu.mem.alloc(8, 4).unwrap();
    rt.cpu.mem.write_u32(ctx, local).unwrap();
    rt.cpu.mem.write_u32(ctx + 4, marks).unwrap();
    let body = arm_code(
        &mut rt,
        &[
            0xe92d_4070, // push {r4,r5,r6,lr}
            0xe1a0_4001, // context
            0xe594_5000, // storage
            0xe595_6000, // vtable
            0xe1a0_0005,
            0xe596_300c,
            0xe12f_ff33, // Lock
            0xe594_1004,
            0xe591_2000,
            0xe282_2001,
            0xe581_2000,
            0xe1a0_0005,
            0xe596_3010,
            0xe12f_ff33, // Unlock
            0xe3a0_0000,
            0xe8bd_8070,
        ],
    );
    method(&mut rt, "ILocalStorage", "Lock", local, &[]);
    let thread = create(&mut rt, g::AEECLSID_THREAD);
    start_thread(&mut rt, thread, 4096, body, ctx).unwrap();
    rt.pump(0).unwrap();
    assert_eq!(
        rt.cpu.mem.read_u32(marks).unwrap(),
        0,
        "the instruction after Lock has not executed"
    );
    assert_eq!(rt.threads[0].state, ThreadState::Suspended);
    method(&mut rt, "ILocalStorage", "Unlock", local, &[]);
    assert_eq!(
        rt.cpu.mem.read_u32(marks).unwrap(),
        0,
        "unlock queues a continuation"
    );
    rt.pump(0).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(marks).unwrap(), 1);
    assert_eq!(rt.threads[0].state, ThreadState::Ended(0));
    method(&mut rt, "ILocalStorage", "Lock", local, &[]);
    method(&mut rt, "ILocalStorage", "Unlock", local, &[]);
}

#[test]
fn service_u05_storage_outlives_its_owner_while_a_face_is_held() {
    let mut rt = Runtime::new();
    let owner = create(&mut rt, g::AEECLSID_QoSSpec);
    let local = storage(&mut rt, owner, g::AEEIID_LOCALSTORAGE);
    let entry = rt.cpu.mem.alloc(20, 4).unwrap();
    method(&mut rt, "ILocalStorage", "Add", local, &[9, entry]);
    method(&mut rt, "IQoSSpec", "Release", owner, &[]);
    assert_eq!(
        method(&mut rt, "ILocalStorage", "Get", local, &[9, entry + 16]),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(entry + 16).unwrap(), entry);
    assert_eq!(method(&mut rt, "ILocalStorage", "Release", local, &[]), 0);
    assert!(rt.hle.object(local).is_none());
    assert_eq!(
        rt.cpu.mem.read_u32(entry + 16).unwrap(),
        entry,
        "entries remain caller-owned"
    );
}

#[test]
#[ignore = "requires the upstream Unicode Shift-JIS mapping supplied in QUOIN_SJIS_REFERENCE"]
fn service_u02_matches_the_external_unicode_reference_exhaustively() {
    use crate::charset::Charset;
    let path = std::env::var("QUOIN_SJIS_REFERENCE").expect("path to Unicode SHIFTJIS.TXT");
    let text = std::fs::read_to_string(path).unwrap();
    let mut expected = std::collections::HashMap::new();
    for line in text.lines() {
        let mut words = line.split('#').next().unwrap().split_whitespace();
        if let (Some(code), Some(point)) = (words.next(), words.next()) {
            expected.insert(
                u16::from_str_radix(code.trim_start_matches("0x"), 16).unwrap(),
                u32::from_str_radix(point.trim_start_matches("0x"), 16).unwrap(),
            );
        }
    }
    // The SDK extends the original table with otherwise undefined ASCII/control bytes.
    for point in 0..128u16 {
        expected.entry(point).or_insert(u32::from(point));
    }
    let mut rt = Runtime::new();
    let at = rt.cpu.mem.alloc(2, 2).unwrap();
    for code in 0..=u16::MAX {
        let bytes = if code < 256 {
            vec![code as u8]
        } else {
            code.to_be_bytes().to_vec()
        };
        // A two-byte input beginning with an ASCII/kana character is two separate characters.
        if code >= 256 && !matches!(bytes[0],0x81..=0x9f|0xe0..=0xfc) {
            continue;
        }
        rt.cpu.mem.write_bytes(at, &bytes).unwrap();
        let actual = Charset::Sjis
            .decode(&rt.cpu.mem, at, bytes.len() as u32)
            .ok()
            .map(|(point, _)| point);
        assert_eq!(actual, expected.get(&code).copied(), "Shift-JIS {code:04x}");
        if let Some(point) = actual {
            assert_eq!(
                Charset::Sjis.encode(point),
                Some(bytes),
                "reverse {point:04x}"
            );
        }
    }
}

#[test]
fn service_u01_extension_queries_the_pbuffer_pitch_without_allocating_pixels() {
    let mut rt = Runtime::new();
    let attrs = rt.cpu.mem.alloc(20, 4).unwrap();
    for (i, value) in [0x3057, 3, 0x3056, 2, 0x3038].into_iter().enumerate() {
        rt.cpu.mem.write_u32(attrs + i as u32 * 4, value).unwrap();
    }
    let surface = rt
        .egl
        .method(
            "eglCreatePbufferSurface",
            0,
            &[0, 1, attrs],
            &mut rt.cpu.mem,
            &mut rt.display,
        )
        .unwrap();
    assert_ne!(surface, 0);
    let context = rt.egl.create_context(&rt.cpu.mem, 0, 0).unwrap();
    assert!(rt.egl.make_current(surface, surface, context));
    let out = rt.cpu.mem.alloc(4, 4).unwrap();
    // Consume all remaining guest heap space so a metadata query cannot allocate a temporary.
    loop {
        let (_, largest, _) = rt.cpu.mem.heap_ram_stats();
        if largest < 4 {
            break;
        }
        rt.cpu.mem.alloc(largest, 4).unwrap();
    }
    assert!(rt.cpu.mem.alloc(4, 4).is_err());
    assert_eq!(
        rt.egl
            .proc_call(
                "eglGetColorBufferInfoQUALCOMM",
                &[0x30c7, out],
                &mut rt.cpu.mem,
                &mut rt.display
            )
            .unwrap(),
        1
    );
    assert_eq!(
        rt.cpu.mem.read_u32(out).unwrap(),
        3 * u32::from(rt.display.device.depth / 8)
    );
    rt.cpu.mem.write_u32(out, 0xa5a5a5a5).unwrap();
    assert_eq!(
        rt.egl
            .proc_call(
                "eglGetColorBufferInfoQUALCOMM",
                &[0xffff, out],
                &mut rt.cpu.mem,
                &mut rt.display
            )
            .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), 0xa5a5a5a5);
}

#[test]
fn service_u02_zero_replacement_is_a_unicode_nul() {
    let mut rt = Runtime::new();
    let conv = charset(&mut rt, "UTF-8", "Shift_JIS", 0);
    let (result, bytes, counts) = convert(&mut rt, conv, "😀".as_bytes(), 4);
    assert_eq!(result, 0);
    assert_eq!(bytes, [0]);
    assert_eq!(counts, [4, 0, 1, 3, 5]);
}

#[test]
fn service_u05_primordial_contention_consumes_an_owner_continuation_in_the_outer_batch() {
    let mut rt = Runtime::new();
    let owner = rt.shell;
    let local = storage(&mut rt, owner, g::AEEIID_LOCALSTORAGE);
    let marks = rt.cpu.mem.alloc(4, 4).unwrap();
    let suspend = trap_site(&mut rt, abi::method_of("IThread", "Suspend").unwrap());
    let ctx = rt.cpu.mem.alloc(12, 4).unwrap();
    for (i, value) in [local, marks, suspend].into_iter().enumerate() {
        rt.cpu.mem.write_u32(ctx + i as u32 * 4, value).unwrap();
    }
    let body = arm_code(
        &mut rt,
        &[
            0xe92d_41f0,
            0xe1a0_7000,
            0xe1a0_4001,
            0xe594_5000,
            0xe595_6000,
            0xe1a0_0005,
            0xe596_300c,
            0xe12f_ff33, // Lock storage
            0xe1a0_0007,
            0xe594_3008,
            0xe12f_ff33, // Suspend owning thread
            0xe1a0_0005,
            0xe596_3010,
            0xe12f_ff33, // Unlock on resumption
            0xe594_1004,
            0xe3a0_2001,
            0xe581_2000,
            0xe3a0_0000,
            0xe8bd_81f0,
        ],
    );
    let thread = create(&mut rt, g::AEECLSID_THREAD);
    start_thread(&mut rt, thread, 4096, body, ctx).unwrap();
    rt.pump(0).unwrap();
    assert_eq!(rt.threads[0].state, ThreadState::Suspended);
    let cb = method(&mut rt, "IThread", "GetResumeCBK", thread, &[]);
    rt.dispatcher_resume(cb, false).unwrap();
    rt.dispatcher.detach();
    method(&mut rt, "ILocalStorage", "Lock", local, &[]);
    assert_eq!(
        rt.cpu.mem.read_u32(marks).unwrap(),
        1,
        "the owner unlocked before the primordial Lock returned"
    );
    assert_eq!(rt.threads[0].state, ThreadState::Ended(0));
    method(&mut rt, "ILocalStorage", "Unlock", local, &[]);
}

#[test]
fn service_u03_a_callback_can_rearm_itself_for_the_next_transition() {
    let mut rt = Runtime::new();
    let display = new_display(&mut rt);
    let cb = rt.cpu.mem.alloc(28, 4).unwrap();
    rt.cpu.mem.fill(cb, 28, 0).unwrap();
    let ctx = rt.cpu.mem.alloc(16, 4).unwrap();
    let arm = rt.guest_slot(display, "IDisplay", "NotifyEnable").unwrap();
    for (i, value) in [display, cb, arm, 0].into_iter().enumerate() {
        rt.cpu.mem.write_u32(ctx + i as u32 * 4, value).unwrap();
    }
    let body = arm_code(
        &mut rt,
        &[
            0xe92d_4010,
            0xe1a0_4000,
            0xe594_100c,
            0xe281_1001,
            0xe584_100c,
            0xe594_0000,
            0xe594_1004,
            0xe594_3008,
            0xe12f_ff33,
            0xe8bd_8010,
        ],
    );
    rt.cpu.mem.write_u32(cb + 16, body).unwrap();
    rt.cpu.mem.write_u32(cb + 20, ctx).unwrap();
    a_stack(&mut rt, 256);
    method(&mut rt, "IDisplay", "NotifyEnable", display, &[cb]);
    for (enabled, count) in [(false, 1), (true, 2), (false, 3)] {
        rt.set_display_enabled(enabled).unwrap();
        assert_eq!(rt.cpu.mem.read_u32(ctx + 12).unwrap(), count);
        assert_ne!(
            rt.cpu.mem.read_u32(cb + 8).unwrap(),
            0,
            "the newly registered callback survives"
        );
    }
}

#[test]
fn service_u06_setters_and_destructor_call_guest_owned_reference_methods() {
    let mut rt = Runtime::new();
    let add = arm_code(
        &mut rt,
        &[
            0xe590_1004,
            0xe281_1001,
            0xe580_1004,
            0xe1a0_0001,
            0xe12f_ff1e,
        ],
    );
    let release = arm_code(
        &mut rt,
        &[
            0xe590_1004,
            0xe241_1001,
            0xe580_1004,
            0xe1a0_0001,
            0xe12f_ff1e,
        ],
    );
    let vt = rt.cpu.mem.alloc(12, 4).unwrap();
    rt.cpu.mem.write_u32(vt, add).unwrap();
    rt.cpu.mem.write_u32(vt + 4, release).unwrap();
    let guest = rt.cpu.mem.alloc(8, 4).unwrap();
    rt.cpu.mem.write_u32(guest, vt).unwrap();
    rt.cpu.mem.write_u32(guest + 4, 1).unwrap();
    let spec = create(&mut rt, g::AEECLSID_QoSSpec);
    method(&mut rt, "IQoSSpec", "SetRxFlowSpec", spec, &[guest]);
    assert_eq!(rt.cpu.mem.read_u32(guest + 4).unwrap(), 2);
    method(&mut rt, "IQoSSpec", "Release", spec, &[]);
    assert_eq!(rt.cpu.mem.read_u32(guest + 4).unwrap(), 1);
}

#[test]
fn service_u02_an_explicit_registry_handler_precedes_the_builtin_converter() {
    let mut rt = Runtime::new();
    let registry = create(&mut rt, g::AEECLSID_REGISTRY);
    let name = rt.cpu.mem.alloc(8, 4).unwrap();
    rt.cpu.mem.write_bytes(name, b"UTF-8\0").unwrap();
    let replacement = g::AEECLSID_QoSSpec;
    assert_eq!(
        method(
            &mut rt,
            "IRegistry",
            "SetHandler",
            registry,
            &[g::AEEIID_ICharsetConv, name, replacement]
        ),
        0
    );
    assert_eq!(
        method(
            &mut rt,
            "IRegistry",
            "GetHandler",
            registry,
            &[g::AEEIID_ICharsetConv, name]
        ),
        replacement
    );
    assert_eq!(
        method(
            &mut rt,
            "IRegistry",
            "SetHandler",
            registry,
            &[g::AEEIID_ICharsetConv, name, 0]
        ),
        0
    );
    assert_eq!(
        method(
            &mut rt,
            "IRegistry",
            "GetHandler",
            registry,
            &[g::AEEIID_ICharsetConv, name]
        ),
        g::AEECLSID_SJISConv
    );
}
