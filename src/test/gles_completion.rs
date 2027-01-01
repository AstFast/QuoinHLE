use super::*;

fn memory() -> Mem {
    let mut m = Mem::new();
    m.set_heap(crate::layout::HEAP_BASE, crate::layout::HEAP_LIMIT);
    m
}
fn error(gl: &mut Gles, e: &mut Egl, m: &mut Mem) -> u32 {
    gl.method("IGL", "GetError", &[], m, e).unwrap()
}
fn image(
    gl: &mut Gles,
    e: &mut Egl,
    m: &mut Mem,
    target: u32,
    id: u32,
    w: u32,
    h: u32,
    rgba: &[u8],
) {
    let bind = if target == GL_TEXTURE_2D {
        target
    } else {
        GL_TEXTURE_CUBE_MAP
    };
    call(gl, e, m, "BindTexture", &[bind, id]);
    let p = m.alloc(rgba.len() as u32, 4).unwrap();
    m.write_bytes(p, rgba).unwrap();
    call(
        gl,
        e,
        m,
        "TexImage2D",
        &[target, 0, GL_RGBA, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, p],
    );
    call(
        gl,
        e,
        m,
        "TexParameteri",
        &[bind, GL_TEXTURE_MIN_FILTER, GL_NEAREST],
    );
    call(
        gl,
        e,
        m,
        "TexParameteri",
        &[bind, GL_TEXTURE_MAG_FILTER, GL_NEAREST],
    );
    m.free(p);
}
fn crop(gl: &mut Gles, e: &mut Egl, m: &mut Mem, rect: [i32; 4]) {
    let p = m.alloc(16, 4).unwrap();
    for (i, v) in rect.into_iter().enumerate() {
        m.write_u32(p + i as u32 * 4, v as u32).unwrap();
    }
    call(gl, e, m, "TexParameteriv", &[GL_TEXTURE_2D, 0x8b9d, p]);
    m.free(p);
}
fn triangle(gl: &mut Gles, e: &mut Egl, m: &mut Mem) {
    call(gl, e, m, "Begin", &[GL_TRIANGLES]);
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0)] {
        call(gl, e, m, "Vertex2f", &[bits(x), bits(y)]);
    }
    call(gl, e, m, "End", &[]);
}
fn drawtex(gl: &mut Gles, e: &mut Egl, m: &mut Mem, z: f32, w: f32, h: f32) {
    call(gl, e, m, "DrawTexfOES", &[0, 0, bits(z), bits(w), bits(h)]);
}

#[test]
fn texture_targets_have_independent_bindings_enables_and_cube_priority() {
    let (mut gl, mut e, id) = fixture(4, 4);
    let mut m = memory();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        1,
        1,
        1,
        &[0, 255, 0, 255],
    );
    for face in 0..6 {
        image(
            &mut gl,
            &mut e,
            &mut m,
            GL_TEXTURE_CUBE_MAP_POSITIVE_X + face,
            2,
            1,
            1,
            &[255, 0, 0, 255],
        );
    }
    let p = m.alloc(4, 4).unwrap();
    call(
        &mut gl,
        &mut e,
        &mut m,
        "GetIntegerv",
        &[GL_TEXTURE_BINDING_2D, p],
    );
    assert_eq!(m.read_u32(p).unwrap(), 1);
    call(&mut gl, &mut e, &mut m, "GetIntegerv", &[0x8514, p]);
    assert_eq!(m.read_u32(p).unwrap(), 2);
    for target in [GL_TEXTURE_2D, GL_TEXTURE_CUBE_MAP] {
        call(&mut gl, &mut e, &mut m, "Enable", &[target]);
    }
    call(&mut gl, &mut e, &mut m, "TexCoord3f", &[0, 0, bits(1.0)]);
    triangle(&mut gl, &mut e, &mut m);
    assert_eq!(e.surfaces[&id].pixel(1, 1), [255, 0, 0, 255]);
    call(&mut gl, &mut e, &mut m, "Disable", &[GL_TEXTURE_CUBE_MAP]);
    triangle(&mut gl, &mut e, &mut m);
    assert_eq!(e.surfaces[&id].pixel(1, 1), [0, 255, 0, 255]);
}

#[test]
fn a_texture_name_cannot_change_its_target_and_default_objects_are_separate() {
    let (mut gl, mut e, _) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(4, 4).unwrap();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        1,
        1,
        &[1, 2, 3, 255],
    );
    call(
        &mut gl,
        &mut e,
        &mut m,
        "BindTexture",
        &[GL_TEXTURE_CUBE_MAP, 7],
    );
    assert_eq!(error(&mut gl, &mut e, &mut m), GL_INVALID_OPERATION);
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        0,
        1,
        1,
        &[0, 255, 0, 255],
    );
    for face in 0..6 {
        image(
            &mut gl,
            &mut e,
            &mut m,
            GL_TEXTURE_CUBE_MAP_POSITIVE_X + face,
            0,
            1,
            1,
            &[255, 0, 0, 255],
        );
    }
    call(&mut gl, &mut e, &mut m, "BindTexture", &[GL_TEXTURE_2D, 0]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "GetTexParameteriv",
        &[GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, p],
    );
    assert_eq!(m.read_u32(p).unwrap(), GL_NEAREST);
    assert_eq!(gl.texture_data(0).unwrap().2, [0, 255, 0, 255]);
}

#[test]
fn drawtex_crop_flip_and_all_parameter_vector_types_are_observed() {
    let (mut gl, mut e, id) = fixture(4, 2);
    let mut m = memory();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        1,
        4,
        1,
        &[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ],
    );
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    crop(&mut gl, &mut e, &mut m, [3, 0, -2, 1]);
    assert_eq!(error(&mut gl, &mut e, &mut m), GL_NO_ERROR);
    let p = m.alloc(20, 4).unwrap();
    for name in [
        "DrawTexfvOES",
        "DrawTexxvOES",
        "DrawTexivOES",
        "DrawTexsvOES",
    ] {
        call(&mut gl, &mut e, &mut m, "Clear", &[0x4000]);
        for (i, v) in [0, 0, 0, 2, 1].into_iter().enumerate() {
            if name == "DrawTexsvOES" {
                m.write_u16(p + i as u32 * 2, v).unwrap();
            } else {
                let v = if name == "DrawTexfvOES" {
                    bits(v as f32)
                } else if name == "DrawTexxvOES" {
                    v * 65536
                } else {
                    v
                };
                m.write_u32(p + i as u32 * 4, v).unwrap();
            }
        }
        call(&mut gl, &mut e, &mut m, name, &[p]);
        assert_eq!(e.surfaces[&id].pixel(0, 0), [0, 0, 255, 255], "{name}");
        assert_eq!(e.surfaces[&id].pixel(1, 0), [0, 255, 0, 255], "{name}");
    }
}

#[test]
fn drawtex_combines_all_units_and_uses_supplied_depth_range_mapping() {
    let (mut gl, mut e, id) = fixture(4, 4);
    let mut m = memory();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        1,
        1,
        1,
        &[255, 0, 0, 255],
    );
    crop(&mut gl, &mut e, &mut m, [0, 0, 1, 1]);
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    call(&mut gl, &mut e, &mut m, "ActiveTexture", &[GL_TEXTURE1]);
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        2,
        1,
        1,
        &[0, 255, 0, 255],
    );
    crop(&mut gl, &mut e, &mut m, [0, 0, 1, 1]);
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "TexEnvi",
        &[GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_ADD],
    );
    call(&mut gl, &mut e, &mut m, "ActiveTexture", &[GL_TEXTURE0]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "DepthRangef",
        &[bits(0.2), bits(0.8)],
    );
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_DEPTH_TEST]);
    drawtex(&mut gl, &mut e, &mut m, 0.75, 2.0, 2.0);
    assert_eq!(e.surfaces[&id].pixel(0, 0), [255, 255, 0, 255]);
    assert!((e.surfaces[&id].depth[0] - 0.65).abs() < 1e-6);
    drawtex(&mut gl, &mut e, &mut m, 1.0, 2.0, 2.0);
    assert!((e.surfaces[&id].depth[0] - 0.65).abs() < 1e-6);
}

#[test]
fn drawtex_validates_size_and_works_without_texturing() {
    let (mut gl, mut e, id) = fixture(4, 4);
    let mut m = memory();
    call(
        &mut gl,
        &mut e,
        &mut m,
        "Color4f",
        &[0, bits(1.0), 0, bits(1.0)],
    );
    drawtex(&mut gl, &mut e, &mut m, 0.5, 2.0, 2.0);
    assert_eq!(e.surfaces[&id].pixel(0, 0), [0, 255, 0, 255]);
    drawtex(&mut gl, &mut e, &mut m, 0.0, 0.0, 1.0);
    assert_eq!(error(&mut gl, &mut e, &mut m), GL_INVALID_VALUE);
}

#[test]
fn ordinary_points_and_lines_are_textured_and_points_are_centered() {
    let (mut gl, mut e, id) = fixture(8, 8);
    let mut m = memory();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        1,
        1,
        1,
        &[255, 0, 0, 255],
    );
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    call(&mut gl, &mut e, &mut m, "PointSize", &[bits(3.0)]);
    call(&mut gl, &mut e, &mut m, "Begin", &[GL_POINTS]);
    call(&mut gl, &mut e, &mut m, "Vertex2f", &[0, 0]);
    call(&mut gl, &mut e, &mut m, "End", &[]);
    assert_eq!(e.surfaces[&id].pixel(3, 4), [255, 0, 0, 255]);
    assert_eq!(e.surfaces[&id].pixel(6, 4), [0; 4]);
    call(&mut gl, &mut e, &mut m, "Clear", &[0x4000]);
    call(&mut gl, &mut e, &mut m, "Begin", &[GL_LINES]);
    for x in [-1.0, 1.0] {
        call(&mut gl, &mut e, &mut m, "Vertex2f", &[bits(x), 0]);
    }
    call(&mut gl, &mut e, &mut m, "End", &[]);
    assert_eq!(e.surfaces[&id].pixel(4, 4), [255, 0, 0, 255]);
}

#[test]
fn point_and_line_clipping_includes_frustum_and_user_planes() {
    let (mut gl, mut e, id) = fixture(8, 8);
    let mut m = memory();
    call(&mut gl, &mut e, &mut m, "Begin", &[GL_POINTS]);
    call(&mut gl, &mut e, &mut m, "Vertex3f", &[0, 0, bits(2.0)]);
    call(&mut gl, &mut e, &mut m, "End", &[]);
    assert!(e.surfaces[&id].rgba.iter().all(|v| *v == 0));
    let p = m.alloc(16, 4).unwrap();
    for (i, v) in [1.0, 0.0, 0.0, 0.0].into_iter().enumerate() {
        m.write_u32(p + i as u32 * 4, bits(v)).unwrap();
    }
    call(&mut gl, &mut e, &mut m, "ClipPlanef", &[GL_CLIP_PLANE0, p]);
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_CLIP_PLANE0]);
    call(&mut gl, &mut e, &mut m, "Begin", &[GL_LINES]);
    for x in [-1.0, 1.0] {
        call(&mut gl, &mut e, &mut m, "Vertex2f", &[bits(x), 0]);
    }
    call(&mut gl, &mut e, &mut m, "End", &[]);
    assert_eq!(e.surfaces[&id].pixel(2, 4), [0; 4]);
    assert_eq!(e.surfaces[&id].pixel(5, 4), [255; 4]);
}

#[test]
fn line_crossing_the_eye_plane_is_clipped_before_perspective_divide() {
    let (mut gl, mut e, id) = fixture(8, 8);
    let mut m = memory();
    gl.matrices[1].current = Mat4::perspective_rh_gl(std::f32::consts::FRAC_PI_2, 1.0, 1.0, 10.0);
    call(&mut gl, &mut e, &mut m, "Begin", &[GL_LINES]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "Vertex3f",
        &[bits(-1.5), 0, bits(1.0)],
    );
    call(&mut gl, &mut e, &mut m, "Vertex3f", &[0, 0, bits(-2.0)]);
    call(&mut gl, &mut e, &mut m, "End", &[]);
    assert!(e.surfaces[&id].rgba.iter().any(|v| *v != 0));
}

#[test]
fn line_texture_coordinates_are_perspective_correct() {
    let (mut gl, mut e, id) = fixture(8, 8);
    let mut m = memory();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        1,
        4,
        1,
        &[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ],
    );
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    call(&mut gl, &mut e, &mut m, "Begin", &[GL_LINES]);
    call(&mut gl, &mut e, &mut m, "TexCoord2f", &[0, 0]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "Vertex4f",
        &[bits(-1.0), 0, 0, bits(1.0)],
    );
    call(&mut gl, &mut e, &mut m, "TexCoord2f", &[bits(1.0), 0]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "Vertex4f",
        &[bits(2.0), 0, 0, bits(2.0)],
    );
    call(&mut gl, &mut e, &mut m, "End", &[]);
    assert_eq!(e.surfaces[&id].pixel(4, 4), [0, 255, 0, 255]);
}

#[test]
fn point_sprite_coord_replace_is_per_unit_and_uses_top_to_bottom_t() {
    let (mut gl, mut e, id) = fixture(8, 8);
    let mut m = memory();
    let p = m.alloc(4, 4).unwrap();
    call(&mut gl, &mut e, &mut m, "ActiveTexture", &[GL_TEXTURE1]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "TexEnvi",
        &[GL_POINT_SPRITE_OES, GL_COORD_REPLACE_OES, 1],
    );
    call(&mut gl, &mut e, &mut m, "ActiveTexture", &[GL_TEXTURE0]);
    m.write_u32(p, 99).unwrap();
    call(
        &mut gl,
        &mut e,
        &mut m,
        "GetTexEnviv",
        &[GL_POINT_SPRITE_OES, GL_COORD_REPLACE_OES, p],
    );
    assert_eq!(m.read_u32(p).unwrap(), 0);
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        1,
        1,
        2,
        &[255, 0, 0, 255, 0, 0, 255, 255],
    );
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_POINT_SPRITE_OES]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "TexEnvi",
        &[GL_POINT_SPRITE_OES, GL_COORD_REPLACE_OES, 1],
    );
    call(&mut gl, &mut e, &mut m, "PointSize", &[bits(4.0)]);
    call(&mut gl, &mut e, &mut m, "Begin", &[GL_POINTS]);
    call(&mut gl, &mut e, &mut m, "Vertex2f", &[0, 0]);
    call(&mut gl, &mut e, &mut m, "End", &[]);
    assert_eq!(e.surfaces[&id].pixel(3, 5), [255, 0, 0, 255]);
    assert_eq!(e.surfaces[&id].pixel(3, 2), [0, 0, 255, 255]);
}

#[test]
fn shared_texture_bindings_survive_deletion_and_public_name_reuse() {
    let (mut a, mut e, id) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(4, 4).unwrap();
    image(
        &mut a,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        1,
        1,
        &[255, 0, 0, 255],
    );
    let mut b = Gles::new();
    b.viewport = [0, 0, 4, 4];
    b.restore_shareable(&a.shareable_snapshot());
    call(&mut b, &mut e, &mut m, "BindTexture", &[GL_TEXTURE_2D, 7]);
    call(&mut b, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    m.write_u32(p, 7).unwrap();
    call(&mut a, &mut e, &mut m, "DeleteTextures", &[1, p]);
    image(
        &mut a,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        1,
        1,
        &[0, 0, 255, 255],
    );
    b.restore_shareable(&a.shareable_snapshot());
    triangle(&mut b, &mut e, &mut m);
    assert_eq!(e.surfaces[&id].pixel(1, 1), [255, 0, 0, 255]);
    call(&mut b, &mut e, &mut m, "BindTexture", &[GL_TEXTURE_2D, 7]);
    triangle(&mut b, &mut e, &mut m);
    assert_eq!(e.surfaces[&id].pixel(1, 1), [0, 0, 255, 255]);
}

#[test]
fn shared_texture_updates_are_visible_to_existing_bindings_without_copying() {
    let (mut a, mut e, id) = fixture(4, 4);
    let mut m = memory();
    image(
        &mut a,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        1,
        1,
        &[255, 0, 0, 255],
    );
    let mut b = Gles::new();
    b.viewport = [0, 0, 4, 4];
    b.restore_shareable(&a.shareable_snapshot());
    call(&mut b, &mut e, &mut m, "BindTexture", &[GL_TEXTURE_2D, 7]);
    call(&mut b, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    image(
        &mut a,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        1,
        1,
        &[0, 255, 0, 255],
    );
    triangle(&mut b, &mut e, &mut m);
    assert_eq!(e.surfaces[&id].pixel(1, 1), [0, 255, 0, 255]);
}

#[test]
fn shared_fbo_texture_attachment_does_not_write_into_reused_namespace_name() {
    let (mut a, mut e, _) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(4, 4).unwrap();
    image(
        &mut a,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        2,
        2,
        &[255, 0, 0, 255].repeat(4),
    );
    let mut b = Gles::new();
    b.viewport = [0, 0, 2, 2];
    b.restore_shareable(&a.shareable_snapshot());
    call(
        &mut b,
        &mut e,
        &mut m,
        "BindFramebufferOES",
        &[GL_FRAMEBUFFER_OES, 3],
    );
    call(
        &mut b,
        &mut e,
        &mut m,
        "FramebufferTexture2DOES",
        &[
            GL_FRAMEBUFFER_OES,
            GL_COLOR_ATTACHMENT0_OES,
            GL_TEXTURE_2D,
            7,
            0,
        ],
    );
    m.write_u32(p, 7).unwrap();
    call(&mut a, &mut e, &mut m, "DeleteTextures", &[1, p]);
    image(
        &mut a,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        2,
        2,
        &[0, 0, 255, 255].repeat(4),
    );
    b.restore_shareable(&a.shareable_snapshot());
    call(
        &mut b,
        &mut e,
        &mut m,
        "ClearColor",
        &[0, bits(1.0), 0, bits(1.0)],
    );
    call(&mut b, &mut e, &mut m, "Clear", &[0x4000]);
    a.restore_shareable(&b.shareable_snapshot());
    assert_eq!(a.texture_data(7).unwrap().2, [0, 0, 255, 255].repeat(4));
}

fn framebuffer(gl: &mut Gles, e: &mut Egl, m: &mut Mem, name: u32, texture: u32) {
    call(gl, e, m, "BindFramebufferOES", &[GL_FRAMEBUFFER_OES, name]);
    call(
        gl,
        e,
        m,
        "FramebufferTexture2DOES",
        &[
            GL_FRAMEBUFFER_OES,
            GL_COLOR_ATTACHMENT0_OES,
            GL_TEXTURE_2D,
            texture,
            0,
        ],
    );
}
fn renderbuffer(gl: &mut Gles, e: &mut Egl, m: &mut Mem, name: u32, w: u32, h: u32) {
    call(
        gl,
        e,
        m,
        "BindRenderbufferOES",
        &[GL_RENDERBUFFER_OES, name],
    );
    call(
        gl,
        e,
        m,
        "RenderbufferStorageOES",
        &[GL_RENDERBUFFER_OES, GL_DEPTH24_STENCIL8_OES, w, h],
    );
}

#[test]
fn retained_renderbuffer_storage_and_fbo_writes_do_not_touch_reused_names() {
    let (mut a, mut e, _) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(4, 4).unwrap();
    renderbuffer(&mut a, &mut e, &mut m, 7, 2, 2);
    let old = a.renderbuffers.object(7).unwrap();
    let weak = old.weak();
    drop(old);
    let mut b = Gles::new();
    b.restore_shareable(&a.shareable_snapshot());
    call(
        &mut b,
        &mut e,
        &mut m,
        "BindRenderbufferOES",
        &[GL_RENDERBUFFER_OES, 7],
    );
    call(
        &mut b,
        &mut e,
        &mut m,
        "BindFramebufferOES",
        &[GL_FRAMEBUFFER_OES, 1],
    );
    for slot in [GL_DEPTH_ATTACHMENT_OES, GL_STENCIL_ATTACHMENT_OES] {
        call(
            &mut b,
            &mut e,
            &mut m,
            "FramebufferRenderbufferOES",
            &[GL_FRAMEBUFFER_OES, slot, GL_RENDERBUFFER_OES, 7],
        );
    }
    m.write_u32(p, 7).unwrap();
    call(&mut a, &mut e, &mut m, "DeleteRenderbuffersOES", &[1, p]);
    renderbuffer(&mut a, &mut e, &mut m, 7, 3, 3);
    call(
        &mut b,
        &mut e,
        &mut m,
        "RenderbufferStorageOES",
        &[GL_RENDERBUFFER_OES, GL_DEPTH24_STENCIL8_OES, 2, 2],
    );
    call(&mut b, &mut e, &mut m, "ClearDepthf", &[bits(0.25)]);
    call(&mut b, &mut e, &mut m, "ClearStencil", &[9]);
    call(&mut b, &mut e, &mut m, "Clear", &[0x100 | 0x400]);
    let new = a.renderbuffers.get(&7).unwrap();
    assert_eq!((new.width, new.height), (3, 3));
    assert_eq!(new.depth, [1.0; 9]);
    assert_eq!(new.stencil, [0; 9]);
    drop(new);
    {
        let old = weak.upgrade().unwrap();
        let old = old.lock();
        assert_eq!(old.depth, [0.25; 4]);
        assert_eq!(old.stencil, [9; 4]);
    }
    call(
        &mut b,
        &mut e,
        &mut m,
        "BindRenderbufferOES",
        &[GL_RENDERBUFFER_OES, 0],
    );
    m.write_u32(p, 1).unwrap();
    call(&mut b, &mut e, &mut m, "DeleteFramebuffersOES", &[1, p]);
    assert!(weak.upgrade().is_none());
}

#[test]
fn deleting_texture_detaches_only_the_current_framebuffer_and_reclaims_after_last_attachment() {
    let (mut gl, mut e, _) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(4, 4).unwrap();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        2,
        2,
        &[255, 0, 0, 255].repeat(4),
    );
    let old = gl.textures.object(7).unwrap();
    let weak = old.weak();
    drop(old);
    framebuffer(&mut gl, &mut e, &mut m, 1, 7);
    framebuffer(&mut gl, &mut e, &mut m, 2, 7);
    let namespace = gl.shareable_snapshot();
    m.write_u32(p, 7).unwrap();
    call(&mut gl, &mut e, &mut m, "DeleteTextures", &[1, p]);
    assert_eq!(gl.bound_texture[0], 0);
    assert_eq!(gl.framebuffers[&2].color, 0);
    assert_eq!(gl.framebuffers[&1].color, 7);
    assert_eq!(
        gl.framebuffer_status(2),
        GL_FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT_OES
    );
    call(
        &mut gl,
        &mut e,
        &mut m,
        "BindFramebufferOES",
        &[GL_FRAMEBUFFER_OES, 1],
    );
    assert_eq!(gl.framebuffer_status(1), GL_FRAMEBUFFER_COMPLETE_OES);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "ClearColor",
        &[0, bits(1.0), 0, bits(1.0)],
    );
    call(&mut gl, &mut e, &mut m, "Clear", &[0x4000]);
    assert_eq!(
        weak.upgrade().unwrap().lock().rgba,
        [0, 255, 0, 255].repeat(4)
    );
    m.write_u32(p, 1).unwrap();
    call(&mut gl, &mut e, &mut m, "DeleteFramebuffersOES", &[1, p]);
    assert!(weak.upgrade().is_none());
    drop(namespace);
}

#[test]
fn deleting_renderbuffer_keeps_unbound_framebuffer_attachments() {
    let (mut gl, mut e, _) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(4, 4).unwrap();
    renderbuffer(&mut gl, &mut e, &mut m, 7, 2, 2);
    let object = gl.renderbuffers.object(7).unwrap();
    let weak = object.weak();
    drop(object);
    for f in [1, 2] {
        call(
            &mut gl,
            &mut e,
            &mut m,
            "BindFramebufferOES",
            &[GL_FRAMEBUFFER_OES, f],
        );
        call(
            &mut gl,
            &mut e,
            &mut m,
            "FramebufferRenderbufferOES",
            &[
                GL_FRAMEBUFFER_OES,
                GL_DEPTH_ATTACHMENT_OES,
                GL_RENDERBUFFER_OES,
                7,
            ],
        );
    }
    m.write_u32(p, 7).unwrap();
    call(&mut gl, &mut e, &mut m, "DeleteRenderbuffersOES", &[1, p]);
    assert_eq!(gl.bound_renderbuffer, 0);
    assert_eq!(gl.framebuffers[&2].depth, None);
    assert_eq!(gl.framebuffers[&1].depth, Some(7));
    assert!(weak.upgrade().is_some());
    m.write_u32(p, 1).unwrap();
    call(&mut gl, &mut e, &mut m, "DeleteFramebuffersOES", &[1, p]);
    assert!(weak.upgrade().is_none());
}

#[test]
fn framebuffer_reads_refresh_shared_texture_changes_and_reject_incomplete_draws() {
    let (mut a, mut e, _) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(16, 4).unwrap();
    image(
        &mut a,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        2,
        2,
        &[255, 0, 0, 255].repeat(4),
    );
    let mut b = Gles::new();
    b.restore_shareable(&a.shareable_snapshot());
    framebuffer(&mut b, &mut e, &mut m, 1, 7);
    image(
        &mut a,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        1,
        1,
        &[0, 255, 0, 255],
    );
    call(
        &mut b,
        &mut e,
        &mut m,
        "ReadPixels",
        &[0, 0, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, p],
    );
    assert_eq!(m.read_bytes(p, 4).unwrap(), [0, 255, 0, 255]);
    call(
        &mut b,
        &mut e,
        &mut m,
        "BindFramebufferOES",
        &[GL_FRAMEBUFFER_OES, 2],
    );
    call(&mut b, &mut e, &mut m, "Clear", &[0x4000]);
    assert_eq!(error(&mut b, &mut e, &mut m), 0x0506);
    call(
        &mut b,
        &mut e,
        &mut m,
        "ReadPixels",
        &[0, 0, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, p],
    );
    assert_eq!(error(&mut b, &mut e, &mut m), 0x0506);
}

#[test]
fn crop_is_object_state_with_zero_default_and_numeric_vector_queries() {
    let (mut gl, mut e, _) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(16, 4).unwrap();
    image(&mut gl, &mut e, &mut m, GL_TEXTURE_2D, 7, 1, 1, &[255; 4]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "GetTexParameteriv",
        &[GL_TEXTURE_2D, 0x8b9d, p],
    );
    assert_eq!(m.read_bytes(p, 16).unwrap(), [0; 16]);
    for (i, v) in [-2.0f32, 3.0, 4.0, -5.0].into_iter().enumerate() {
        m.write_u32(p + i as u32 * 4, bits(v)).unwrap();
    }
    call(
        &mut gl,
        &mut e,
        &mut m,
        "TexParameterfv",
        &[GL_TEXTURE_2D, 0x8b9d, p],
    );
    call(&mut gl, &mut e, &mut m, "ActiveTexture", &[GL_TEXTURE1]);
    call(&mut gl, &mut e, &mut m, "BindTexture", &[GL_TEXTURE_2D, 7]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "GetTexParameterxv",
        &[GL_TEXTURE_2D, 0x8b9d, p],
    );
    for (i, v) in [-2i32, 3, 4, -5].into_iter().enumerate() {
        assert_eq!(m.read_u32(p + i as u32 * 4).unwrap() as i32, v * 65536);
    }
    call(
        &mut gl,
        &mut e,
        &mut m,
        "TexParameteri",
        &[GL_TEXTURE_2D, 0x8b9d, 1],
    );
    assert_eq!(error(&mut gl, &mut e, &mut m), GL_INVALID_ENUM);
}

#[test]
fn default_texture_images_are_context_local_and_generated_names_are_not_objects() {
    let (mut a, mut e, _) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(4, 4).unwrap();
    image(
        &mut a,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        0,
        1,
        1,
        &[255, 0, 0, 255],
    );
    let mut b = Gles::new();
    b.restore_shareable(&a.shareable_snapshot());
    assert!(!b.api_texture(0, GL_TEXTURE_2D).uploaded);
    call(&mut a, &mut e, &mut m, "GenTextures", &[1, p]);
    let name = m.read_u32(p).unwrap();
    call(&mut a, &mut e, &mut m, "IsTexture", &[name, p]);
    assert_eq!(m.read_u8(p).unwrap(), 0);
    call(
        &mut a,
        &mut e,
        &mut m,
        "BindTexture",
        &[GL_TEXTURE_2D, name],
    );
    call(&mut a, &mut e, &mut m, "IsTexture", &[name, p]);
    assert_eq!(m.read_u8(p).unwrap(), 1);
}

#[test]
fn drawtex_ignores_vertex_transforms_and_combines_2d_when_cube_is_enabled() {
    let (mut gl, mut e, id) = fixture(4, 4);
    let mut m = memory();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        1,
        1,
        &[0, 255, 0, 255],
    );
    crop(&mut gl, &mut e, &mut m, [0, 0, 1, 1]);
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    for face in 0..6 {
        image(
            &mut gl,
            &mut e,
            &mut m,
            GL_TEXTURE_CUBE_MAP_POSITIVE_X + face,
            8,
            1,
            1,
            &[255, 0, 0, 255],
        );
    }
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_CUBE_MAP]);
    gl.matrices[0].current = Mat4::ZERO;
    gl.matrices[1].current = Mat4::ZERO;
    gl.matrices[2].current = Mat4::ZERO;
    gl.clip_plane_enabled[0] = true;
    gl.clip_planes[0] = [0.0, 0.0, 0.0, -1.0];
    drawtex(&mut gl, &mut e, &mut m, 0.5, 2.0, 2.0);
    assert_eq!(e.surfaces[&id].pixel(0, 0), [0, 255, 0, 255]);
}

#[test]
fn cube_faces_and_mips_survive_other_face_redefinitions_and_incomplete_maps_are_black() {
    let (mut gl, mut e, id) = fixture(4, 4);
    let mut m = memory();
    for face in 0..6 {
        image(
            &mut gl,
            &mut e,
            &mut m,
            GL_TEXTURE_CUBE_MAP_POSITIVE_X + face,
            7,
            2,
            2,
            &[face as u8 * 30, 0, 255, 255].repeat(4),
        );
    }
    call(
        &mut gl,
        &mut e,
        &mut m,
        "GenerateMipmapOES",
        &[GL_TEXTURE_CUBE_MAP],
    );
    assert_eq!(error(&mut gl, &mut e, &mut m), GL_NO_ERROR);
    {
        let t = gl.textures.get(&7).unwrap();
        for face in 0..6 {
            assert_eq!(t.faces[face], [face as u8 * 30, 0, 255, 255].repeat(4));
            assert_eq!(t.cube_levels[0][face], [face as u8 * 30, 0, 255, 255]);
        }
    }
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_CUBE_MAP_POSITIVE_X,
        7,
        1,
        1,
        &[255; 4],
    );
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_CUBE_MAP]);
    call(&mut gl, &mut e, &mut m, "TexCoord3f", &[0, 0, bits(1.0)]);
    triangle(&mut gl, &mut e, &mut m);
    assert_eq!(e.surfaces[&id].pixel(1, 1), [0, 0, 0, 255]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "GenerateMipmapOES",
        &[GL_TEXTURE_CUBE_MAP],
    );
    assert_eq!(error(&mut gl, &mut e, &mut m), GL_INVALID_OPERATION);
}

#[test]
fn cube_depth_uploads_preserve_other_face_values_and_sizes() {
    let (mut gl, mut e, _) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(4, 4).unwrap();
    call(
        &mut gl,
        &mut e,
        &mut m,
        "BindTexture",
        &[GL_TEXTURE_CUBE_MAP, 7],
    );
    for face in 0..6 {
        m.write_u32(p, bits(face as f32 / 8.0)).unwrap();
        call(
            &mut gl,
            &mut e,
            &mut m,
            "TexImage2D",
            &[
                GL_TEXTURE_CUBE_MAP_POSITIVE_X + face,
                0,
                GL_DEPTH_COMPONENT,
                1,
                1,
                0,
                GL_DEPTH_COMPONENT,
                GL_FLOAT,
                p,
            ],
        );
    }
    let t = gl.textures.get(&7).unwrap();
    for face in 0..6 {
        assert_eq!(t.cube_depth[0][face], [face as f32 / 8.0]);
        assert_eq!(t.face_sizes[face], Some((1, 1)));
    }
}

#[test]
fn point_sprite_crossbar_samples_all_units_before_combining() {
    let (mut gl, mut e, id) = fixture(8, 8);
    gl.caps.extensions.push_str(" GL_ARB_texture_env_crossbar");
    let mut m = memory();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        1,
        1,
        1,
        &[255, 0, 0, 255],
    );
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "TexEnvi",
        &[GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_COMBINE],
    );
    call(
        &mut gl,
        &mut e,
        &mut m,
        "TexEnvi",
        &[GL_TEXTURE_ENV, GL_COMBINE_RGB, GL_REPLACE],
    );
    call(
        &mut gl,
        &mut e,
        &mut m,
        "TexEnvi",
        &[GL_TEXTURE_ENV, GL_SRC0_RGB, GL_TEXTURE1],
    );
    call(&mut gl, &mut e, &mut m, "ActiveTexture", &[GL_TEXTURE1]);
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        2,
        1,
        2,
        &[255, 0, 0, 255, 0, 0, 255, 255],
    );
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_TEXTURE_2D]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "TexEnvi",
        &[GL_POINT_SPRITE_OES, GL_COORD_REPLACE_OES, 1],
    );
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_POINT_SPRITE_OES]);
    call(&mut gl, &mut e, &mut m, "PointSize", &[bits(4.0)]);
    call(&mut gl, &mut e, &mut m, "Begin", &[GL_POINTS]);
    call(&mut gl, &mut e, &mut m, "Vertex2f", &[0, 0]);
    call(&mut gl, &mut e, &mut m, "End", &[]);
    assert_eq!(e.surfaces[&id].pixel(3, 5), [255, 0, 0, 255]);
    assert_eq!(e.surfaces[&id].pixel(3, 2), [0, 0, 255, 255]);
}

#[test]
fn clipped_flat_lines_keep_original_last_vertex_color_for_both_widths() {
    for width in [1.0, 3.0] {
        let (mut gl, mut e, id) = fixture(8, 8);
        let mut m = memory();
        call(&mut gl, &mut e, &mut m, "ShadeModel", &[GL_FLAT]);
        call(&mut gl, &mut e, &mut m, "LineWidth", &[bits(width)]);
        call(&mut gl, &mut e, &mut m, "Begin", &[GL_LINES]);
        call(
            &mut gl,
            &mut e,
            &mut m,
            "Color4f",
            &[bits(1.0), 0, 0, bits(1.0)],
        );
        call(&mut gl, &mut e, &mut m, "Vertex2f", &[bits(-0.5), 0]);
        call(
            &mut gl,
            &mut e,
            &mut m,
            "Color4f",
            &[0, bits(1.0), 0, bits(1.0)],
        );
        call(&mut gl, &mut e, &mut m, "Vertex2f", &[bits(3.0), 0]);
        call(&mut gl, &mut e, &mut m, "End", &[]);
        assert_eq!(
            e.surfaces[&id].pixel(4, 4),
            [0, 255, 0, 255],
            "width {width}"
        );
    }
}

#[test]
fn cube_compressed_images_and_subimages_preserve_every_other_face_and_2d_binding() {
    let (mut gl, mut e, _) = fixture(4, 4);
    let mut m = memory();
    let p = m.alloc(8, 4).unwrap();
    m.write_bytes(p, &[0u8; 8]).unwrap();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        1,
        1,
        1,
        &[255, 0, 0, 255],
    );
    call(
        &mut gl,
        &mut e,
        &mut m,
        "BindTexture",
        &[GL_TEXTURE_CUBE_MAP, 2],
    );
    for face in 0..6 {
        call(
            &mut gl,
            &mut e,
            &mut m,
            "CompressedTexImage2D",
            &[
                GL_TEXTURE_CUBE_MAP_POSITIVE_X + face,
                0,
                GL_ETC1_RGB8_OES,
                4,
                4,
                0,
                8,
                p,
            ],
        );
    }
    let before = gl.textures.get(&2).unwrap().faces.clone();
    assert!(gl.textures.get(&2).unwrap().cube_complete(0));
    m.write_bytes(p, &[0xffu8; 8]).unwrap();
    call(
        &mut gl,
        &mut e,
        &mut m,
        "CompressedTexSubImage2D",
        &[
            GL_TEXTURE_CUBE_MAP_POSITIVE_X + 3,
            0,
            0,
            0,
            4,
            4,
            GL_ETC1_RGB8_OES,
            8,
            p,
        ],
    );
    assert_eq!(error(&mut gl, &mut e, &mut m), GL_NO_ERROR);
    {
        let t = gl.textures.get(&2).unwrap();
        for face in 0..6 {
            if face == 3 {
                assert_ne!(t.faces[face], before[face]);
            } else {
                assert_eq!(t.faces[face], before[face]);
            }
        }
    }
    assert_eq!(gl.texture_data(1).unwrap().2, [255, 0, 0, 255]);
}

#[test]
fn cube_copy_image_updates_only_its_face_and_retains_the_independent_2d_texture() {
    let (mut gl, mut e, _) = fixture(4, 4);
    let mut m = memory();
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        1,
        1,
        1,
        &[255, 0, 0, 255],
    );
    for face in 0..6 {
        image(
            &mut gl,
            &mut e,
            &mut m,
            GL_TEXTURE_CUBE_MAP_POSITIVE_X + face,
            2,
            2,
            2,
            &[face as u8, 0, 0, 255].repeat(4),
        );
    }
    call(
        &mut gl,
        &mut e,
        &mut m,
        "ClearColor",
        &[0, bits(1.0), 0, bits(1.0)],
    );
    call(&mut gl, &mut e, &mut m, "Clear", &[0x4000]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "CopyTexImage2D",
        &[GL_TEXTURE_CUBE_MAP_POSITIVE_Z, 0, GL_RGBA, 0, 0, 2, 2, 0],
    );
    call(
        &mut gl,
        &mut e,
        &mut m,
        "CopyTexSubImage2D",
        &[GL_TEXTURE_CUBE_MAP_NEGATIVE_Z, 0, 0, 0, 0, 0, 1, 1],
    );
    assert_eq!(error(&mut gl, &mut e, &mut m), GL_NO_ERROR);
    {
        let t = gl.textures.get(&2).unwrap();
        assert_eq!(t.faces[4], [0, 255, 0, 255].repeat(4));
        assert_eq!(t.faces[5][..4], [0, 255, 0, 255]);
        for face in 0..4 {
            assert_eq!(t.faces[face], [face as u8, 0, 0, 255].repeat(4));
        }
    }
    assert_eq!(gl.texture_data(1).unwrap().2, [255, 0, 0, 255]);
}

#[test]
fn framebuffer_attachment_tracks_later_image_definition_and_validates_target_identity() {
    let (mut gl, mut e, _) = fixture(4, 4);
    let mut m = memory();
    call(&mut gl, &mut e, &mut m, "BindTexture", &[GL_TEXTURE_2D, 7]);
    framebuffer(&mut gl, &mut e, &mut m, 1, 7);
    assert_eq!(error(&mut gl, &mut e, &mut m), GL_NO_ERROR);
    assert_eq!(
        gl.framebuffer_status(1),
        GL_FRAMEBUFFER_INCOMPLETE_ATTACHMENT_OES
    );
    image(
        &mut gl,
        &mut e,
        &mut m,
        GL_TEXTURE_2D,
        7,
        2,
        2,
        &[255, 0, 0, 255].repeat(4),
    );
    assert_eq!(gl.framebuffer_status(1), GL_FRAMEBUFFER_COMPLETE_OES);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "FramebufferTexture2DOES",
        &[
            GL_FRAMEBUFFER_OES,
            GL_COLOR_ATTACHMENT0_OES,
            GL_TEXTURE_CUBE_MAP_POSITIVE_X,
            7,
            0,
        ],
    );
    assert_eq!(error(&mut gl, &mut e, &mut m), GL_INVALID_OPERATION);
    assert_eq!(gl.framebuffers[&1].color_target, GL_TEXTURE_2D);
}

#[test]
fn drawtex_scalar_types_and_fragment_masks_scissor_stencil_are_observed() {
    let (mut gl, mut e, id) = fixture(4, 4);
    let mut m = memory();
    call(
        &mut gl,
        &mut e,
        &mut m,
        "Color4f",
        &[bits(1.0), bits(1.0), bits(1.0), bits(1.0)],
    );
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_SCISSOR_TEST]);
    call(&mut gl, &mut e, &mut m, "Scissor", &[1, 1, 2, 2]);
    call(&mut gl, &mut e, &mut m, "ColorMask", &[1, 0, 1, 1]);
    call(&mut gl, &mut e, &mut m, "Enable", &[GL_STENCIL_TEST]);
    call(
        &mut gl,
        &mut e,
        &mut m,
        "StencilFunc",
        &[GL_ALWAYS, 3, 0xff],
    );
    call(
        &mut gl,
        &mut e,
        &mut m,
        "StencilOp",
        &[GL_KEEP, GL_KEEP, GL_REPLACE],
    );
    for name in ["DrawTexsOES", "DrawTexiOES", "DrawTexxOES", "DrawTexfOES"] {
        let arg = |v: u32| {
            if name == "DrawTexxOES" {
                v * 65536
            } else if name == "DrawTexfOES" {
                bits(v as f32)
            } else {
                v
            }
        };
        call(&mut gl, &mut e, &mut m, "Clear", &[0x4000 | 0x400]);
        call(
            &mut gl,
            &mut e,
            &mut m,
            name,
            &[arg(0), arg(0), arg(0), arg(4), arg(4)],
        );
        assert_eq!(e.surfaces[&id].pixel(1, 1), [255, 0, 255, 255]);
        assert_eq!(e.surfaces[&id].pixel(0, 0), [0; 4]);
        assert_eq!(e.surfaces[&id].stencil[5], 3);
    }
}
