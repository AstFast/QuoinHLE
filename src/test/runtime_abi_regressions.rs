use super::*;

fn helper_call(rt: &mut Runtime, name: &str, args: &[u32]) -> Result<u32, Error> {
    rt.cpu.r[..args.len()].copy_from_slice(args);
    let id = abi::helper_id(abi::offset_of("AEEHelperFuncs", name).unwrap());
    rt.dispatch(id, 0)
}

#[test]
fn abi_audit_strncpy_respects_the_requested_count_and_padding() {
    let mut rt = Runtime::new();
    let src = rt.cpu.mem.alloc(2, 4).unwrap();
    rt.cpu.mem.write_bytes(src, b"x\0").unwrap();
    let dst = rt.cpu.mem.alloc(5004, 4).unwrap();
    rt.cpu.mem.write_bytes(dst, &vec![0xa5; 5004]).unwrap();
    assert_eq!(helper_call(&mut rt, "strncpy", &[dst, src, 5000]).unwrap(), dst);
    assert_eq!(rt.cpu.mem.read_u8(dst).unwrap(), b'x');
    assert!(rt.cpu.mem.read_bytes(dst + 1, 4999).unwrap().iter().all(|b| *b == 0));
    assert_eq!(rt.cpu.mem.read_bytes(dst + 5000, 4).unwrap(), [0xa5; 4]);
}

#[test]
fn abi_audit_strncpy_does_not_read_past_count_or_touch_zero_length() {
    let mut rt = Runtime::new();
    rt.cpu.mem.map(0x08000000, 4096);
    rt.cpu.mem.write_bytes(0x08000ffc, b"abcd").unwrap();
    let dst = rt.cpu.mem.alloc(8, 4).unwrap();
    rt.cpu.mem.write_bytes(dst, &[0xa5; 8]).unwrap();
    assert_eq!(helper_call(&mut rt, "strncpy", &[dst, 0x08000ffc, 4]).unwrap(), dst);
    assert_eq!(rt.cpu.mem.read_bytes(dst, 8).unwrap(), [b'a', b'b', b'c', b'd', 0xa5, 0xa5, 0xa5, 0xa5]);
    assert_eq!(helper_call(&mut rt, "strncpy", &[dst, 0xdeadbeef, 0]).unwrap(), dst);
}

#[test]
fn abi_audit_wide_compares_preserve_long_string_differences() {
    let mut rt = Runtime::new();
    let a = rt.cpu.mem.alloc(10002, 4).unwrap();
    let b = rt.cpu.mem.alloc(10002, 4).unwrap();
    let text: Vec<u8> = (0..5000).flat_map(|_| [b'a', 0]).chain([0, 0]).collect();
    rt.cpu.mem.write_bytes(a, &text).unwrap();
    rt.cpu.mem.write_bytes(b, &text).unwrap();
    rt.cpu.mem.write_u16(b + 9000, b'b' as u32).unwrap();
    for name in ["wstrcmp", "wstrncmp", "wstricmp", "wstrnicmp"] {
        assert!((helper_call(&mut rt, name, &[a, b, 5000]).unwrap() as i32) < 0, "{name}");
    }
    assert_eq!(helper_call(&mut rt, "wstrncmp", &[a, b, 4500]).unwrap(), 0);
}

#[test]
fn abi_audit_wide_compares_stop_at_first_difference() {
    let mut rt = Runtime::new();
    rt.cpu.mem.map(0x08000000, 4096);
    rt.cpu.mem.map(0x09000000, 4096);
    rt.cpu.mem.write_u16(0x08000ffe, b'a' as u32).unwrap();
    rt.cpu.mem.write_u16(0x09000ffe, b'b' as u32).unwrap();
    for name in ["wstrcmp", "wstrncmp", "wstricmp", "wstrnicmp"] {
        assert!((helper_call(&mut rt, name, &[0x08000ffe, 0x09000ffe, 5000]).unwrap() as i32) < 0, "{name}");
    }
    assert_eq!(helper_call(&mut rt, "wstrncmp", &[0xdeadbeef, 0xdeadbeef, 0]).unwrap(), 0);
}

#[test]
fn abi_audit_draw_texture_vector_procs_do_not_read_stack_arguments() {
    let mut rt = Runtime::new();
    rt.cpu.mem.map(0x06fff000, 4096);
    let coords = rt.cpu.mem.alloc(20, 4).unwrap();
    let text = rt.cpu.mem.alloc(32, 4).unwrap();
    for name in ["glDrawTexfvOES", "glDrawTexivOES", "glDrawTexsvOES", "glDrawTexxvOES"] {
        rt.cpu.mem.write_bytes(text, format!("{name}\0").as_bytes()).unwrap();
        let proc = rt.egl.method("eglGetProcAddress", 0, &[text], &mut rt.cpu.mem, &mut rt.display).unwrap();
        assert_ne!(proc, 0);
        rt.cpu.r[..4].copy_from_slice(&[coords, 0xdeadbeef, 0xdeadbeef, 0xdeadbeef]);
        rt.cpu.r[13] = 0x07000000;
        let id = rt.cpu.mem.read_u32(proc).unwrap() & 0x00ffffff;
        rt.dispatch(id, proc).unwrap();
    }
}

#[test]
fn abi_audit_object_faces_read_only_declared_arguments() {
    let mut rt = Runtime::new();
    rt.cpu.mem.map(0x06fff000, 4096);
    let out = rt.cpu.mem.alloc(16, 4).unwrap();
    for (iface, method, args) in [
        ("IEGLGetColorBufferInfo", "GetColorBufferInfo", [0x3057, out, out + 4]),
        ("IGLES10", "NormalPointer", [0x1406, 0, out]),
    ] {
        let object = rt.hle.new_object(&mut rt.cpu.mem, iface, g::AEECLSID_EGL, 8, 4, &[]).unwrap();
        rt.cpu.r[0] = object;
        rt.cpu.r[1..4].copy_from_slice(&args);
        rt.cpu.r[13] = 0x07000000;
        rt.dispatch(abi::method_of(iface, method).unwrap(), 0).unwrap();
    }
}
