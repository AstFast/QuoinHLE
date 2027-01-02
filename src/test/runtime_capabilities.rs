use super::*;

fn string(rt: &mut Runtime, text: &str) -> u32 {
    let p = rt.cpu.mem.alloc(text.len() as u32 + 1, 1).unwrap();
    rt.cpu.mem.write_bytes(p, text.as_bytes()).unwrap();
    rt.cpu.mem.write_u8(p + text.len() as u32, 0).unwrap();
    p
}

#[test]
fn capability_bitmap_scaler_filters_keyed_pixels_before_blending() {
    let mut rt = Runtime::new();
    let scaler = rt
        .hle
        .new_object(
            &mut rt.cpu.mem,
            "IBitmapScale",
            g::AEEIID_IBitmapScale,
            8,
            4,
            &[],
        )
        .unwrap();
    let src = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 2, 1, 16)
        .unwrap();
    let dst = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 1, 1, 16)
        .unwrap();
    let sb = rt.display.bitmap(src).unwrap();
    let db = rt.display.bitmap(dst).unwrap();
    rt.cpu.mem.write_u16(sb.px, 0xf81f).unwrap();
    rt.cpu.mem.write_u16(sb.px + 2, 0xf800).unwrap();
    rt.display
        .transparency(&mut rt.cpu.mem, src, 0xf81f)
        .unwrap();
    rt.cpu.mem.write_u16(db.px, 0x001f).unwrap();
    let id = abi::method_of("IBitmapScale", "Scale").unwrap();
    assert_eq!(
        call_many(&mut rt, id, scaler, &[src, 0, dst, 0, 0, 2]).unwrap(),
        g::AEE_SUCCESS
    );
    assert_eq!(
        rt.cpu.mem.read_u16(db.px).unwrap(),
        0x780f,
        "the transparent half contributes coverage, never its magenta RGB"
    );
}

#[test]
fn capability_bitmap_device_preferences_change_the_actual_framebuffer() {
    let mut rt = Runtime::new();
    let bitmap = rt.display.device_bitmap();
    let dev = rt
        .hle
        .new_object(
            &mut rt.cpu.mem,
            "IBitmapDev2",
            g::AEEIID_IBitmapDev2,
            8,
            4,
            &[],
        )
        .unwrap();
    rt.dev_of.insert(dev, bitmap);
    let prefs = string(&mut rt, "w:100,h:160,a:0");
    let id = abi::method_of("IBitmapDev2", "SetPrefs").unwrap();
    assert_eq!(
        call_many(&mut rt, id, dev, &[prefs, 15]).unwrap(),
        g::AEE_SUCCESS
    );
    assert_eq!(
        (rt.display.device.width, rt.display.device.height),
        (100, 160)
    );
}

#[test]
fn capability_device_preferences_keep_the_public_pitch_representable() {
    for (depth, supported_width, rejected_width) in [(16, 16383, 16384), (32, 8191, 8192)] {
        let mut rt =
            Runtime::with_device(DeviceProfile::default().with_backing(Some(depth), Some(depth)));
        let shell_display = new_display(&mut rt);
        let id = abi::method_of("IDisplay", "SetPrefs").unwrap();
        let text = format!("w:{supported_width},h:1");
        let prefs = string(&mut rt, &text);
        assert_eq!(
            call_many(&mut rt, id, shell_display, &[prefs, text.len() as u32]).unwrap(),
            g::AEE_SUCCESS
        );
        let original = rt.display.device;
        let pitch_at = abi::offset_of("IDIB", "nPitch").unwrap();
        assert_eq!(
            rt.cpu.mem.read_u16(original.obj + pitch_at).unwrap() as i16 as i32,
            original.pitch
        );
        let text = format!("w:{rejected_width},h:1");
        let prefs = string(&mut rt, &text);
        assert_eq!(
            call_many(&mut rt, id, shell_display, &[prefs, text.len() as u32]).unwrap(),
            g::AEE_EUNSUPPORTED
        );
        assert_eq!(rt.display.device.obj, original.obj);
        assert_eq!(rt.display.device.pitch, original.pitch);
        assert_eq!(rt.display.device.width, original.width);
    }
}

#[test]
fn capability_float_to_wide_string_writes_a_byte_bounded_result() {
    let mut rt = Runtime::new();
    let buf = rt.cpu.mem.alloc(16, 4).unwrap();
    rt.cpu.mem.fill(buf, 16, 0xa5).unwrap();
    let bits = 1.5f64.to_bits();
    assert_eq!(
        call_many(
            &mut rt,
            helper_slot("floattowstr"),
            bits as u32,
            &[(bits >> 32) as u32, buf, 8]
        )
        .unwrap(),
        g::TRUE
    );
    assert_eq!(rt.cpu.mem.read_u16str(buf, 8).unwrap(), vec![49, 46, 53]);
    assert_eq!(rt.cpu.mem.read_u32(buf + 8).unwrap(), 0xa5a5a5a5);
}

#[test]
fn capability_settings_store_roundtrips_values_and_removes_dynamic_defaults() {
    let mut rt = Runtime::new();
    let out = rt.cpu.mem.alloc(4, 4).unwrap();
    assert_eq!(rt.create_settingsreg(out).unwrap(), g::AEE_SUCCESS);
    let store = rt.cpu.mem.read_u32(out).unwrap();
    let key = string(&mut rt, "/game/audio/volume");
    let value = string(&mut rt, "75");
    assert_eq!(
        call_many(&mut rt, abi::settings_id(4), store, &[key, value]).unwrap(),
        g::AEE_SUCCESS
    );
    let buf = rt.cpu.mem.alloc(12, 4).unwrap();
    let need = rt.cpu.mem.alloc(4, 4).unwrap();
    assert_eq!(
        call_many(&mut rt, abi::settings_id(3), store, &[key, buf, 12, need]).unwrap(),
        g::AEE_SUCCESS
    );
    assert_eq!(rt.cpu.mem.read_cstr(buf, 12).unwrap(), b"75");
    assert_eq!(rt.cpu.mem.read_u32(need).unwrap(), 3);
    assert_eq!(
        call_many(&mut rt, abi::settings_id(6), store, &[key]).unwrap(),
        g::AEE_SUCCESS
    );
    assert_eq!(
        call_many(&mut rt, abi::settings_id(3), store, &[key, buf, 12, need]).unwrap(),
        g::AEE_EBADITEM
    );
}

fn store(rt: &mut Runtime) -> u32 {
    let out = rt.cpu.mem.alloc(4, 4).unwrap();
    assert_eq!(rt.create_settingsreg(out).unwrap(), g::AEE_SUCCESS);
    rt.cpu.mem.read_u32(out).unwrap()
}

#[test]
fn capability_settings_subtrees_enumerate_one_based_and_survive_save_reload() {
    let mut rt = Runtime::new();
    let s = store(&mut rt);
    let key = string(&mut rt, "/game/audio/volume");
    let value = string(&mut rt, "12345");
    assert_eq!(
        call_many(&mut rt, abi::settings_id(4), s, &[key, value]).unwrap(),
        0
    );
    let root = string(&mut rt, "/");
    let out = rt.cpu.mem.alloc(32, 4).unwrap();
    let need = rt.cpu.mem.alloc(4, 4).unwrap();
    assert_eq!(
        call_many(&mut rt, abi::settings_id(9), s, &[root, 1, out, 32, need]).unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_cstr(out, 32).unwrap(), b"game/");
    assert_eq!(
        call_many(&mut rt, abi::settings_id(9), s, &[root, 0, out, 32, need]).unwrap(),
        g::AEE_EBADITEM
    );
    let subkey = string(&mut rt, "/game/audio");
    assert_eq!(
        call_many(&mut rt, abi::settings_id(10), s, &[subkey, out]).unwrap(),
        0
    );
    let sub = rt.cpu.mem.read_u32(out).unwrap();
    let local = string(&mut rt, "volume");
    assert_eq!(
        call_many(&mut rt, abi::settings_id(3), sub, &[local, out, 3, need]).unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_cstr(out, 3).unwrap(), b"12");
    assert_eq!(rt.cpu.mem.read_u32(need).unwrap(), 6);
    let files = rt.volume.export_written();
    let mut resumed = Runtime::new();
    assert_eq!(resumed.volume.mount_written(&files).len(), files.len());
    let s = store(&mut resumed);
    let key = string(&mut resumed, "/game/audio/volume");
    let out = resumed.cpu.mem.alloc(16, 4).unwrap();
    assert_eq!(
        call_many(&mut resumed, abi::settings_id(3), s, &[key, out, 16, 0]).unwrap(),
        0
    );
    assert_eq!(resumed.cpu.mem.read_cstr(out, 16).unwrap(), b"12345");
    assert_eq!(
        call_many(&mut resumed, abi::settings_id(5), s, &[key]).unwrap(),
        0
    );
    assert_eq!(
        call_many(&mut resumed, abi::settings_id(3), s, &[key, out, 16, 0]).unwrap(),
        g::AEE_EBADITEM
    );
}

#[test]
fn capability_settings_notifications_hold_the_signal_and_cancel_on_release() {
    let mut rt = Runtime::new();
    let s = store(&mut rt);
    let key = string(&mut rt, "game/volume");
    let one = string(&mut rt, "1");
    let two = string(&mut rt, "2");
    assert_eq!(
        call_many(&mut rt, abi::settings_id(4), s, &[key, one]).unwrap(),
        0
    );
    let code = rt.cpu.mem.alloc(16, 4).unwrap();
    for (i, insn) in [0xe5901000, 0xe2811001, 0xe5801000, 0xe12fff1e]
        .into_iter()
        .enumerate()
    {
        rt.cpu.mem.write_u32(code + i as u32 * 4, insn).unwrap();
    }
    let counter = rt.cpu.mem.alloc(4, 4).unwrap();
    let sig = rt
        .hle
        .new_object(&mut rt.cpu.mem, "ISignal", g::AEEIID_ISignal, 8, 4, &[])
        .unwrap();
    rt.signals.push(Signal {
        sig,
        ctl: 0,
        pfn: code,
        cx: counter,
        enabled: true,
        pending: false,
    });
    let out = rt.cpu.mem.alloc(4, 4).unwrap();
    let parent = string(&mut rt, "game");
    assert_eq!(
        call_many(&mut rt, abi::settings_id(7), s, &[parent, sig, out]).unwrap(),
        0
    );
    let registration = rt.cpu.mem.read_u32(out).unwrap();
    assert_eq!(
        rt.cpu
            .mem
            .read_u32(sig + rt.hle.object(sig).unwrap().refs_off)
            .unwrap(),
        2
    );
    assert_eq!(
        call_many(&mut rt, abi::settings_id(4), s, &[key, two]).unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(counter).unwrap(), 1);
    rt.signal_enable(sig).unwrap();
    assert_eq!(
        call_many(&mut rt, abi::settings_id(4), s, &[key, two]).unwrap(),
        0
    );
    assert_eq!(
        rt.cpu.mem.read_u32(counter).unwrap(),
        1,
        "setting the same value is not a change"
    );
    let unrelated = string(&mut rt, "games/volume");
    assert_eq!(
        call_many(&mut rt, abi::settings_id(4), s, &[unrelated, one]).unwrap(),
        0
    );
    assert_eq!(
        rt.cpu.mem.read_u32(counter).unwrap(),
        1,
        "URI segment boundaries matter"
    );
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IQI", "Release").unwrap(),
            registration,
            &[]
        )
        .unwrap(),
        0
    );
    assert_eq!(
        rt.cpu
            .mem
            .read_u32(sig + rt.hle.object(sig).unwrap().refs_off)
            .unwrap(),
        1
    );
    assert_eq!(
        call_many(&mut rt, abi::settings_id(4), s, &[key, one]).unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(counter).unwrap(), 1);
}

#[test]
fn capability_float_conversion_handles_special_values_and_small_buffers() {
    let mut rt = Runtime::new();
    let out = rt.cpu.mem.alloc(128, 4).unwrap();
    for (value, want) in [
        (-0.0, "-0"),
        (1.0000000000000002, "1.0000000000000002"),
        (f64::INFINITY, "inf"),
        (f64::NEG_INFINITY, "-inf"),
        (f64::NAN, "nan"),
    ] {
        let b = value.to_bits();
        assert_eq!(
            call_many(
                &mut rt,
                helper_slot("floattowstr"),
                b as u32,
                &[(b >> 32) as u32, out, 128]
            )
            .unwrap(),
            g::TRUE
        );
        let got = rt.cpu.mem.read_u16str(out, 64).unwrap();
        assert_eq!(String::from_utf16(&got).unwrap(), want);
    }
    rt.cpu.mem.fill(out, 8, 0x5a).unwrap();
    let bits = 1.5f64.to_bits();
    assert_eq!(
        call_many(
            &mut rt,
            helper_slot("floattowstr"),
            bits as u32,
            &[(bits >> 32) as u32, out, 3]
        )
        .unwrap(),
        g::FALSE
    );
    assert_eq!(rt.cpu.mem.read_u16(out).unwrap(), 0);
    assert_eq!(rt.cpu.mem.read_u16(out + 2).unwrap(), 0x5a5a);
}

#[test]
fn capability_scaler_factory_and_device_faces_are_reachable() {
    let mut rt = Runtime::new();
    let out = rt.cpu.mem.alloc(4, 4).unwrap();
    let shell = rt.shell;
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IShell", "CreateInstance").unwrap(),
            shell,
            &[g::AEECLSID_BilinearScale, out]
        )
        .unwrap(),
        0
    );
    let scaler = rt.cpu.mem.read_u32(out).unwrap();
    assert_eq!(rt.hle.object(scaler).unwrap().iface, "IBitmapScale");
    let device = rt.display.device_bitmap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IBitmap", "QueryInterface").unwrap(),
            device,
            &[g::AEEIID_IBitmapDev2, out]
        )
        .unwrap(),
        0
    );
    let face = rt.cpu.mem.read_u32(out).unwrap();
    let settings = string(&mut rt, "w:96,h:128");
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IBitmapDev2", "SetPrefs").unwrap(),
            face,
            &[settings, 10]
        )
        .unwrap(),
        0
    );
    assert_eq!(
        (rt.display.device.width, rt.display.device.height),
        (96, 128)
    );
    let defaults = string(&mut rt, "w:,h:*");
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_of("IBitmapDev2", "SetPrefs").unwrap(),
            face,
            &[defaults, 6]
        )
        .unwrap(),
        0
    );
    assert_eq!(
        (rt.display.device.width, rt.display.device.height),
        (rt.device.width, rt.device.height)
    );
}

#[test]
fn capability_scaler_keeps_truecolor_precision_and_snapshots_overlapping_pixels() {
    let mut rt = Runtime::with_device(DeviceProfile::default().with_backing(Some(32), Some(32)));
    let scaler = rt
        .hle
        .new_object(
            &mut rt.cpu.mem,
            "IBitmapScale",
            g::AEECLSID_BilinearScale,
            8,
            4,
            &[],
        )
        .unwrap();
    let src = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 2, 1, 32)
        .unwrap();
    let dst = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 3, 1, 32)
        .unwrap();
    let sb = rt.display.bitmap(src).unwrap();
    let db = rt.display.bitmap(dst).unwrap();
    rt.cpu.mem.write_u32(sb.px, 0x00010203).unwrap();
    rt.cpu.mem.write_u32(sb.px + 4, 0x00050607).unwrap();
    let scale = abi::method_of("IBitmapScale", "Scale").unwrap();
    assert_eq!(
        call_many(&mut rt, scale, scaler, &[src, 0, dst, 0, 0, 0]).unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(db.px + 4).unwrap(), 0x00030405);
    let source = rt.cpu.mem.alloc(8, 2).unwrap();
    let destination = rt.cpu.mem.alloc(8, 2).unwrap();
    Rect::new(0, 0, 2, 1)
        .write(&mut rt.cpu.mem, source)
        .unwrap();
    Rect::new(1, 0, 2, 1)
        .write(&mut rt.cpu.mem, destination)
        .unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            scale,
            scaler,
            &[dst, source, dst, destination, 0, 0]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(db.px + 4).unwrap(), 0x00010203);
    assert_eq!(rt.cpu.mem.read_u32(db.px + 8).unwrap(), 0x00030405);
}

#[test]
fn capability_scaler_preserves_coverage_and_ignores_it_for_opaque_requests() {
    let mut rt = Runtime::new();
    let scaler = rt
        .hle
        .new_object(
            &mut rt.cpu.mem,
            "IBitmapScale",
            g::AEECLSID_BilinearScale,
            8,
            4,
            &[],
        )
        .unwrap();
    let src = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 2, 1, 16)
        .unwrap();
    let dst = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 1, 1, 16)
        .unwrap();
    let sb = rt.display.bitmap(src).unwrap();
    let db = rt.display.bitmap(dst).unwrap();
    rt.cpu.mem.write_u16(sb.px, 0x07e0).unwrap();
    rt.cpu.mem.write_u16(sb.px + 2, 0xf800).unwrap();
    rt.cpu.mem.write_u16(db.px, 0x001f).unwrap();
    rt.display
        .set_alpha(src, AlphaMap::new(vec![0, 255], 2))
        .unwrap();
    rt.display
        .set_alpha(dst, AlphaMap::new(vec![0], 1))
        .unwrap();
    let id = abi::method_of("IBitmapScale", "Scale").unwrap();
    assert_eq!(
        call_many(&mut rt, id, scaler, &[src, 0, dst, 0, 0, 1]).unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u16(db.px).unwrap(), 0xf800);
    assert_eq!(rt.display.picture_alpha(dst, 1).unwrap().at(0, 0), 127);
    assert_eq!(
        call_many(&mut rt, id, scaler, &[src, 0, dst, 0, 0, 0]).unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u16(db.px).unwrap(), 0x7be0);
    assert!(rt.display.picture_alpha(dst, 1).is_none());
}

#[test]
fn capability_scaler_clips_the_result_without_restarting_the_sampling_origin() {
    let mut rt = Runtime::new();
    let scaler = rt
        .hle
        .new_object(
            &mut rt.cpu.mem,
            "IBitmapScale",
            g::AEECLSID_BilinearScale,
            8,
            4,
            &[],
        )
        .unwrap();
    let src = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 2, 1, 16)
        .unwrap();
    let dst = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 4, 1, 16)
        .unwrap();
    let sb = rt.display.bitmap(src).unwrap();
    let db = rt.display.bitmap(dst).unwrap();
    rt.cpu.mem.write_u16(sb.px, 0xf800).unwrap();
    rt.cpu.mem.write_u16(sb.px + 2, 0x001f).unwrap();
    for i in 0..4 {
        rt.cpu.mem.write_u16(db.px + i * 2, 0x07e0).unwrap();
    }
    let clip = rt.cpu.mem.alloc(8, 2).unwrap();
    Rect::new(2, 0, 1, 1).write(&mut rt.cpu.mem, clip).unwrap();
    let id = abi::method_of("IBitmapScale", "Scale").unwrap();
    assert_eq!(
        call_many(&mut rt, id, scaler, &[src, 0, dst, 0, clip, 0]).unwrap(),
        0
    );
    assert_eq!(
        (0..4)
            .map(|i| rt.cpu.mem.read_u16(db.px + i * 2).unwrap())
            .collect::<Vec<_>>(),
        [0x07e0, 0x07e0, 0x3817, 0x07e0]
    );
}

#[test]
fn capability_scaler_reads_the_published_dib_color_schemes() {
    let mut rt = Runtime::with_device(DeviceProfile::default().with_backing(Some(32), Some(32)));
    let scaler = rt
        .hle
        .new_object(
            &mut rt.cpu.mem,
            "IBitmapScale",
            g::AEECLSID_BilinearScale,
            8,
            4,
            &[],
        )
        .unwrap();
    let src = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 1, 1, 32)
        .unwrap();
    let dst = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 1, 1, 32)
        .unwrap();
    let sb = rt.display.bitmap(src).unwrap();
    let db = rt.display.bitmap(dst).unwrap();
    let at = abi::offset_of("IDIB", "nDepth").unwrap();
    let id = abi::method_of("IBitmapScale", "Scale").unwrap();
    for (depth, scheme, pixel, want) in [
        (16, 15, 0x7c00, 0xff0000),
        (24, 24, 0x010203, 0x010203),
        (32, 18, 0x3f000, 0xff0000),
    ] {
        rt.cpu
            .mem
            .write_u32(src + at, depth | (scheme << 8))
            .unwrap();
        rt.cpu.mem.write_u32(sb.px, pixel).unwrap();
        assert_eq!(
            call_many(&mut rt, id, scaler, &[src, 0, dst, 0, 0, 0]).unwrap(),
            0
        );
        assert_eq!(rt.cpu.mem.read_u32(db.px).unwrap(), want);
    }
    let p = rt.cpu.mem.alloc(16, 4).unwrap();
    for (i, v) in [0, 0xff0000, 0x00ff00, 0x0000ff].into_iter().enumerate() {
        rt.cpu.mem.write_u32(p + i as u32 * 4, v).unwrap();
    }
    rt.cpu.mem.write_u32(src + at, 2).unwrap();
    rt.cpu
        .mem
        .write_u32(src + abi::offset_of("IDIB", "cx").unwrap(), 4 | (1 << 16))
        .unwrap();
    rt.cpu
        .mem
        .write_u32(
            src + abi::offset_of("IDIB", "nPitch").unwrap(),
            1 | (4 << 16),
        )
        .unwrap();
    rt.cpu
        .mem
        .write_u32(src + abi::offset_of("IDIB", "pRGB").unwrap(), p)
        .unwrap();
    rt.cpu.mem.write_u8(sb.px, 0x1b).unwrap();
    let dst = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 4, 1, 32)
        .unwrap();
    let db = rt.display.bitmap(dst).unwrap();
    assert_eq!(
        call_many(&mut rt, id, scaler, &[src, 0, dst, 0, 0, 0]).unwrap(),
        0
    );
    assert_eq!(
        (0..4)
            .map(|i| rt.cpu.mem.read_u32(db.px + i * 4).unwrap())
            .collect::<Vec<_>>(),
        [0, 0xff0000, 0x00ff00, 0x0000ff]
    );
}

#[test]
fn capability_reserved_extension_slots_preserve_buffers_across_sdk_generations() {
    for spec in [
        crate::spec::SpecId::Classic3_1,
        crate::spec::SpecId::Classic4_0,
        crate::spec::SpecId::Mp7_12,
    ] {
        let mut device = DeviceProfile::default();
        device.service_spec = spec;
        let mut rt = Runtime::with_device(device);
        let object = rt
            .hle
            .new_object(
                &mut rt.cpu.mem,
                "INetUtils",
                g::AEECLSID_NETUTILS,
                8,
                4,
                &[],
            )
            .unwrap();
        let buf = rt.cpu.mem.alloc(8, 4).unwrap();
        rt.cpu.mem.fill(buf, 8, 0xa5).unwrap();
        assert_eq!(
            call_many(
                &mut rt,
                abi::method_of("INetUtils", "ExtFunc").unwrap(),
                object,
                &[0x12345678, buf, 8]
            )
            .unwrap(),
            g::AEE_EUNSUPPORTED
        );
        assert_eq!(rt.cpu.mem.read_u32(buf).unwrap(), 0xa5a5a5a5);
        let shell = rt.shell;
        assert_eq!(
            call_many(
                &mut rt,
                abi::method_of("IShell", "Obsolete").unwrap(),
                shell,
                &[]
            )
            .unwrap(),
            g::AEE_EUNSUPPORTED
        );
        assert!(rt.display.quiet.iter().any(|s| s.contains("0x12345678")));
    }
}
