use super::*;

#[test]
fn array_buffers_keep_the_binding_from_each_pointer_call() {
    let mut mem = Mem::new();
    mem.set_heap(crate::layout::HEAP_BASE, crate::layout::HEAP_LIMIT);
    let (mut gl, mut egl, _) = fixture(2, 2);
    let data = mem.alloc(16, 4).unwrap();
    fn upload(gl: &mut Gles, egl: &mut Egl, mem: &mut Mem, data: u32, id: u32, words: &[u32]) {
        for (i, word) in words.iter().enumerate() { mem.write_u32(data + i as u32 * 4, *word).unwrap(); }
        call(gl, egl, mem, "BindBuffer", &[0x8892, id]);
        call(gl, egl, mem, "BufferData", &[0x8892, words.len() as u32 * 4, data, 0x88e4]);
    }
    upload(&mut gl, &mut egl, &mut mem, data, 1, &[bits(0.25), bits(0.5)]);
    call(&mut gl, &mut egl, &mut mem, "VertexPointer", &[2, GL_FLOAT, 0, 0]);
    upload(&mut gl, &mut egl, &mut mem, data, 2, &[bits(0.0), bits(1.0), bits(0.0), bits(1.0)]);
    call(&mut gl, &mut egl, &mut mem, "ColorPointer", &[4, GL_FLOAT, 0, 0]);
    upload(&mut gl, &mut egl, &mut mem, data, 3, &[bits(0.75), bits(0.125)]);
    call(&mut gl, &mut egl, &mut mem, "TexCoordPointer", &[2, GL_FLOAT, 0, 0]);
    call(&mut gl, &mut egl, &mut mem, "BindBuffer", &[0x8892, 0]);
    for cap in [GL_VERTEX_ARRAY, GL_COLOR_ARRAY, GL_TEXTURE_COORD_ARRAY] {
        call(&mut gl, &mut egl, &mut mem, "EnableClientState", &[cap]);
    }
    let vertices = gl.read_arrays(0, 1, &mem).unwrap();
    assert_eq!(vertices[0].pos, Vec3::new(0.25, 0.5, 0.0));
    assert_eq!(vertices[0].color, [0.0, 1.0, 0.0, 1.0]);
    assert_eq!(vertices[0].tex[0], [0.75, 0.125]);
    for (query, expected) in [(0x8896, 1), (0x8898, 2), (0x889a, 3)] {
        call(&mut gl, &mut egl, &mut mem, "GetIntegerv", &[query, data]);
        assert_eq!(mem.read_u32(data).unwrap(), expected);
    }
}

#[test]
fn shared_arrays_survive_storage_replacement_deletion_and_name_reuse() {
    let mut mem = Mem::new();
    mem.set_heap(crate::layout::HEAP_BASE, crate::layout::HEAP_LIMIT);
    let (mut first, mut egl, _) = fixture(2, 2);
    let data = mem.alloc(8, 4).unwrap();
    mem.write_u32(data, bits(0.25)).unwrap();
    mem.write_u32(data + 4, bits(0.5)).unwrap();
    call(&mut first, &mut egl, &mut mem, "BindBuffer", &[0x8892, 7]);
    call(&mut first, &mut egl, &mut mem, "BufferData", &[0x8892, 8, data, 0x88e4]);
    let mut second = Gles::new();
    second.restore_shareable(&first.shareable_snapshot());
    call(&mut second, &mut egl, &mut mem, "BindBuffer", &[0x8892, 7]);
    call(&mut second, &mut egl, &mut mem, "VertexPointer", &[2, GL_FLOAT, 0, 0]);
    call(&mut second, &mut egl, &mut mem, "EnableClientState", &[GL_VERTEX_ARRAY]);
    mem.write_u32(data, bits(-0.25)).unwrap();
    mem.write_u32(data + 4, bits(-0.5)).unwrap();
    call(&mut first, &mut egl, &mut mem, "BufferData", &[0x8892, 8, data, 0x88e4]);
    mem.write_u32(data, 7).unwrap();
    call(&mut first, &mut egl, &mut mem, "DeleteBuffers", &[1, data]);
    second.restore_shareable(&first.shareable_snapshot());
    assert_eq!(second.read_arrays(0, 1, &mem).unwrap()[0].pos, Vec3::new(-0.25, -0.5, 0.0));
    call(&mut second, &mut egl, &mut mem, "BindBuffer", &[0x8892, 7]);
    mem.write_u32(data, bits(0.75)).unwrap();
    mem.write_u32(data + 4, bits(0.125)).unwrap();
    call(&mut second, &mut egl, &mut mem, "BufferData", &[0x8892, 8, data, 0x88e4]);
    assert_eq!(second.read_arrays(0, 1, &mem).unwrap()[0].pos, Vec3::new(-0.25, -0.5, 0.0));
    call(&mut second, &mut egl, &mut mem, "VertexPointer", &[2, GL_FLOAT, 0, 0]);
    assert_eq!(second.read_arrays(0, 1, &mem).unwrap()[0].pos, Vec3::new(0.75, 0.125, 0.0));
    assert!(second.retired_buffers.lock().unwrap().is_empty());
    assert!(mem.heap_audit().is_ok());
}

#[test]
fn graphics_fault_history_is_bounded_and_does_not_consume_gl_errors() {
    let mut mem = Mem::new();
    mem.set_heap(crate::layout::HEAP_BASE, crate::layout::HEAP_LIMIT);
    let (mut gl, mut egl, _) = fixture(2, 2);
    for _ in 0..20 {
        call(&mut gl, &mut egl, &mut mem, "Enable", &[0]);
        let report = gl.diagnostic_state();
        assert!(report.contains("IGL::Enable error=0x0500 args=[00000000]"), "{report}");
        assert_eq!(gl.method("IGL", "GetError", &[], &mut mem, &mut egl).unwrap(), GL_INVALID_ENUM);
    }
    let report = gl.diagnostic_state();
    assert!(report.contains("error=0x0000"));
    assert_eq!(report.matches("gl_error ").count(), 8);
}

#[test]
fn buffer_storage_exhaustion_reports_gl_error_and_preserves_old_bytes() {
    let mut mem = Mem::new();
    mem.set_heap(crate::layout::HEAP_BASE, crate::layout::HEAP_BASE + 4096);
    let (mut gl, mut egl, _) = fixture(2, 2);
    let data = mem.alloc(8, 4).unwrap();
    mem.write_u32(data, bits(0.25)).unwrap();
    mem.write_u32(data + 4, bits(0.5)).unwrap();
    call(&mut gl, &mut egl, &mut mem, "BindBuffer", &[0x8892, 1]);
    call(&mut gl, &mut egl, &mut mem, "BufferData", &[0x8892, 8, data, 0x88e4]);
    call(&mut gl, &mut egl, &mut mem, "VertexPointer", &[2, GL_FLOAT, 0, 0]);
    call(&mut gl, &mut egl, &mut mem, "BufferData", &[0x8892, 16384, 0, 0x88e4]);
    assert_eq!(gl.method("IGL", "GetError", &[], &mut mem, &mut egl).unwrap(), 0x0505);
    call(&mut gl, &mut egl, &mut mem, "EnableClientState", &[GL_VERTEX_ARRAY]);
    assert_eq!(gl.read_arrays(0, 1, &mem).unwrap()[0].pos, Vec3::new(0.25, 0.5, 0.0));
}

#[test]
fn replacing_and_deleting_buffers_releases_guest_heap_storage() {
    let mut mem = Mem::new();
    mem.set_heap(crate::layout::HEAP_BASE, crate::layout::HEAP_LIMIT);
    let (mut gl, mut egl, _) = fixture(2, 2);
    let list = mem.alloc(4, 4).unwrap();
    mem.write_u32(list, 1).unwrap();
    let before = mem.heap_ram_stats();
    call(&mut gl, &mut egl, &mut mem, "BindBuffer", &[0x8892, 1]);
    for _ in 0..16 { call(&mut gl, &mut egl, &mut mem, "BufferData", &[0x8892, 1024, 0, 0x88e4]); }
    call(&mut gl, &mut egl, &mut mem, "DeleteBuffers", &[1, list]);
    assert_eq!(mem.heap_ram_stats(), before);
    assert!(mem.heap_audit().is_ok());
}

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
