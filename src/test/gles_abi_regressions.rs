use super::*;

#[test]
fn abi_audit_color_buffer_faces_return_the_same_native_pixels() {
    let (mut mem, mut display) = display_fixture();
    let mut egl = Egl::new();
    let dib = display.device_bitmap();
    let surface = egl.method("eglCreateWindowSurface", 0, &[0, 1, dib, 0], &mut mem, &mut display).unwrap();
    let ctx = egl.create_context(&mem, 0, 0).unwrap();
    assert!(egl.make_current(surface, surface, ctx));
    let out = mem.alloc(4, 4).unwrap();
    assert_eq!(egl.color_buffer("GetColorBuffer", &[out], &mut mem, &display).unwrap(), 0);
    let legacy = mem.read_u32(out).unwrap();
    let direct = egl.method("eglGetColorBufferQUALCOMM", 0, &[], &mut mem, &mut display).unwrap();
    assert_eq!(legacy, direct);
    assert_ne!(legacy, dib);
}

#[test]
fn abi_audit_gl_reads_the_read_surface_and_syncs_its_native_writes() {
    let (mut mem, mut display) = display_fixture();
    let (mut gl, mut egl, draw) = fixture(2, 2);
    let read = egl.alloc();
    let mut other = Surface::new(2, 2, SurfaceKind::Pbuffer);
    other.rgba = [0, 0, 255, 255].repeat(4);
    egl.surfaces.insert(read, other);
    egl.surfaces.get_mut(&draw).unwrap().rgba = [255, 0, 0, 255].repeat(4);
    egl.read = Some(read);
    let out = mem.alloc(16, 4).unwrap();
    call(&mut gl, &mut egl, &mut mem, "ReadPixels", &[0, 0, 1, 1, 0x1908, 0x1401, out]);
    assert_eq!(mem.read_bytes(out, 4).unwrap(), [0, 0, 255, 255]);
    egl.current = Some(read);
    let pixels = egl.method("eglGetColorBufferQUALCOMM", 0, &[], &mut mem, &mut display).unwrap();
    mem.write_u16(pixels, 0x07e0).unwrap();
    egl.current = Some(draw);
    call(&mut gl, &mut egl, &mut mem, "ReadPixels", &[0, 1, 1, 1, 0x1908, 0x1401, out]);
    assert_eq!(mem.read_bytes(out, 4).unwrap(), [0, 255, 0, 255]);
    call(&mut gl, &mut egl, &mut mem, "GenTextures", &[1, out]);
    let texture = mem.read_u32(out).unwrap();
    call(&mut gl, &mut egl, &mut mem, "BindTexture", &[0x0de1, texture]);
    call(&mut gl, &mut egl, &mut mem, "CopyTexImage2D", &[0x0de1, 0, 0x1908, 0, 1, 1, 1, 0]);
    assert_eq!(gl.texture_data(texture).unwrap().2[..4], [0, 255, 0, 255]);
}

#[test]
fn abi_audit_egl_initialize_writes_version_and_allows_null_outputs() {
    let (mut mem, mut display) = display_fixture();
    let mut egl = Egl::new();
    let out = mem.alloc(8, 4).unwrap();
    mem.write_bytes(out, &[0xa5; 8]).unwrap();
    assert_eq!(egl.method("eglInitialize", 1, &[1, out, out + 4], &mut mem, &mut display).unwrap(), EGL_TRUE);
    assert_eq!(mem.read_u32(out).unwrap(), 1);
    assert_eq!(mem.read_u32(out + 4).unwrap(), 0);
    assert_eq!(egl.method("eglInitialize", 1, &[1, 0, 0], &mut mem, &mut display).unwrap(), EGL_TRUE);
}

#[test]
fn abi_audit_egl_config_count_queries_agree_across_faces() {
    let (mut mem, mut display) = display_fixture();
    let mut egl = Egl::new();
    let out = mem.alloc(12, 4).unwrap();
    for method in ["eglGetConfigs", "eglChooseConfig"] {
        let args = if method == "eglGetConfigs" { vec![1, 0, 0, out] } else { vec![1, 0, 0, 0, out] };
        assert_eq!(egl.method(method, 1, &args, &mut mem, &mut display).unwrap(), EGL_TRUE);
        assert_eq!(mem.read_u32(out).unwrap(), 1, "{method}");
    }
    for method in ["GetConfigs", "ChooseConfig"] {
        let args = if method == "GetConfigs" { vec![1, 0, 0, out, out + 4] } else { vec![1, 0, 0, 0, out, out + 4] };
        egl.method10(method, 1, &args, &mut mem, &mut display).unwrap();
        assert_eq!(mem.read_u32(out).unwrap(), 1, "{method}");
        assert_eq!(mem.read_u32(out + 4).unwrap(), EGL_TRUE);
    }
}

#[test]
fn abi_audit_egl_current_display_is_empty_after_unbinding() {
    let (mut mem, mut display) = display_fixture();
    let mut egl = Egl::new();
    let out = mem.alloc(4, 4).unwrap();
    assert_eq!(egl.method("eglGetCurrentDisplay", 77, &[], &mut mem, &mut display).unwrap(), 0);
    let ctx = egl.create_context(&mem, 0, 0).unwrap();
    assert!(egl.make_current(0, 0, ctx));
    assert_eq!(egl.method("eglGetCurrentDisplay", 77, &[], &mut mem, &mut display).unwrap(), 77);
    assert!(egl.make_current(0, 0, 0));
    egl.method10("GetCurrentDisplay", 77, &[out], &mut mem, &mut display).unwrap();
    assert_eq!(mem.read_u32(out).unwrap(), 0);
}

#[test]
fn abi_audit_egl_rejects_invalid_swap_surfaces_on_both_faces() {
    let (mut mem, mut display) = display_fixture();
    let mut egl = Egl::new();
    let out = mem.alloc(4, 4).unwrap();
    assert_eq!(egl.method("eglSwapBuffers", 1, &[1, 0xdeadbeef], &mut mem, &mut display).unwrap(), EGL_FALSE);
    assert_eq!(egl.method("eglGetError", 0, &[], &mut mem, &mut display).unwrap(), EGL_BAD_SURFACE);
    egl.method10("SwapBuffers", 1, &[1, 0xdeadbeef, out], &mut mem, &mut display).unwrap();
    assert_eq!(mem.read_u32(out).unwrap(), EGL_FALSE);
    assert_eq!(egl.method("eglGetError", 0, &[], &mut mem, &mut display).unwrap(), EGL_BAD_SURFACE);
    assert_eq!(display.presentations, 0);
}

#[test]
fn abi_audit_egl_query_strings_reuse_implementation_owned_storage() {
    let (mut mem, mut display) = display_fixture();
    let mut egl = Egl::new();
    let out = mem.alloc(4, 4).unwrap();
    for key in [0x3053, 0x3054, 0x3055, 0x308d] {
        let first = egl.method("eglQueryString", 1, &[1, key], &mut mem, &mut display).unwrap();
        let spare = mem.heap_spare();
        for _ in 0..128 {
            assert_eq!(egl.method("eglQueryString", 1, &[1, key], &mut mem, &mut display).unwrap(), first);
            egl.method10("QueryString", 1, &[1, key, out], &mut mem, &mut display).unwrap();
            assert_eq!(mem.read_u32(out).unwrap(), first);
        }
        assert_eq!(mem.heap_spare(), spare);
    }
}
