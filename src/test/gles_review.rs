use super::*;

fn memory() -> Mem {
    let mut mem = Mem::new();
    mem.set_heap(crate::layout::HEAP_BASE, crate::layout::HEAP_LIMIT);
    mem
}
fn error(gl: &mut Gles, egl: &mut Egl, mem: &mut Mem) -> u32 {
    gl.method("IGL", "GetError", &[], mem, egl).unwrap()
}
fn center_point(gl: &mut Gles, egl: &mut Egl, mem: &mut Mem) {
    call(gl, egl, mem, "Begin", &[GL_POINTS]);
    call(gl, egl, mem, "Vertex3f", &[0, 0, 0]);
    call(gl, egl, mem, "End", &[]);
}

#[test]
fn client_array_pointer_does_not_enable_drawing_and_disable_retains_it() {
    let (mut gl, mut egl, id) = fixture(4, 4);
    let mut mem = memory();
    let p = mem.alloc(12, 4).unwrap();
    mem.fill(p, 12, 0).unwrap();
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "VertexPointer",
        &[2, GL_FLOAT, 0, p],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "DrawArrays",
        &[GL_POINTS, 0, 1],
    );
    assert_eq!(egl.surfaces[&id].pixel(2, 2), [0; 4]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "EnableClientState",
        &[GL_VERTEX_ARRAY],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "DrawArrays",
        &[GL_POINTS, 0, 1],
    );
    assert_eq!(egl.surfaces[&id].pixel(2, 2), [255; 4]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "DisableClientState",
        &[GL_VERTEX_ARRAY],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "GetPointerv",
        &[GL_VERTEX_ARRAY_POINTER, p + 8],
    );
    assert_eq!(mem.read_u32(p + 8).unwrap(), p);
    call(&mut gl, &mut egl, &mut mem, "Clear", &[0x4000]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "EnableClientState",
        &[GL_VERTEX_ARRAY],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "DrawArrays",
        &[GL_POINTS, 0, 1],
    );
    assert_eq!(egl.surfaces[&id].pixel(2, 2), [255; 4]);
}

#[test]
fn disabled_color_array_is_not_read_and_its_vbo_binding_survives() {
    let (mut gl, mut egl, id) = fixture(4, 4);
    let mut mem = memory();
    let p = mem.alloc(16, 4).unwrap();
    mem.fill(p, 16, 0).unwrap();
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "VertexPointer",
        &[2, GL_FLOAT, 0, p],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "EnableClientState",
        &[GL_VERTEX_ARRAY],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "BindBuffer",
        &[GL_ARRAY_BUFFER, 7],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "BufferData",
        &[GL_ARRAY_BUFFER, 16, p, 0x88e4],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "ColorPointer",
        &[4, GL_FLOAT, 0, 0],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "BindBuffer",
        &[GL_ARRAY_BUFFER, 0],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "EnableClientState",
        &[GL_COLOR_ARRAY],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "DisableClientState",
        &[GL_COLOR_ARRAY],
    );
    call(&mut gl, &mut egl, &mut mem, "GetIntegerv", &[0x8898, p + 8]);
    assert_eq!(mem.read_u32(p + 8).unwrap(), 7);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "DrawArrays",
        &[GL_POINTS, 0, 1],
    );
    assert_eq!(egl.surfaces[&id].pixel(2, 2), [255; 4]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "EnableClientState",
        &[GL_COLOR_ARRAY],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "DrawArrays",
        &[GL_POINTS, 0, 1],
    );
    assert_eq!(egl.surfaces[&id].pixel(2, 2), [0; 4]);
}

#[test]
fn integer_texcoords_are_not_normalized_and_omitted_components_have_defaults() {
    let (mut gl, mut egl, _) = fixture(4, 4);
    let mut mem = memory();
    let p = mem.alloc(16, 4).unwrap();
    mem.fill(p, 8, 0).unwrap();
    mem.write_u16(p + 8, 2).unwrap();
    mem.write_u16(p + 10, (-3i16) as u16 as u32).unwrap();
    gl.current.tex_r[0] = 8.0;
    gl.current.tex_q[0] = 9.0;
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "VertexPointer",
        &[2, GL_FLOAT, 0, p],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "TexCoordPointer",
        &[2, GL_SHORT, 0, p + 8],
    );
    for cap in [GL_VERTEX_ARRAY, GL_TEXTURE_COORD_ARRAY] {
        call(&mut gl, &mut egl, &mut mem, "EnableClientState", &[cap]);
    }
    let v = gl.read_arrays(0, 1, &mem).unwrap()[0];
    assert_eq!(v.tex[0], [2.0, -3.0]);
    assert_eq!([v.tex_r[0], v.tex_q[0]], [0.0, 1.0]);
}

#[test]
fn texcoord_pointer_query_uses_client_active_unit() {
    let (mut gl, mut egl, _) = fixture(4, 4);
    let mut mem = memory();
    let p = mem.alloc(24, 4).unwrap();
    for (unit, ptr) in [(GL_TEXTURE0, p), (GL_TEXTURE1, p + 8)] {
        call(&mut gl, &mut egl, &mut mem, "ClientActiveTexture", &[unit]);
        call(
            &mut gl,
            &mut egl,
            &mut mem,
            "TexCoordPointer",
            &[2, GL_FLOAT, 0, ptr],
        );
        call(
            &mut gl,
            &mut egl,
            &mut mem,
            "GetPointerv",
            &[GL_TEXTURE_COORD_ARRAY_POINTER, p + 16],
        );
        assert_eq!(mem.read_u32(p + 16).unwrap(), ptr);
    }
}

#[test]
fn texture_matrix_stacks_belong_to_the_active_texture_unit() {
    let (mut gl, mut egl, _) = fixture(4, 4);
    let mut mem = memory();
    let p = mem.alloc(64, 4).unwrap();
    call(&mut gl, &mut egl, &mut mem, "MatrixMode", &[GL_TEXTURE]);
    call(&mut gl, &mut egl, &mut mem, "ActiveTexture", &[GL_TEXTURE1]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "Translatef",
        &[bits(0.5), 0, 0],
    );
    call(&mut gl, &mut egl, &mut mem, "PushMatrix", &[]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "Translatef",
        &[bits(0.25), 0, 0],
    );
    call(&mut gl, &mut egl, &mut mem, "ActiveTexture", &[GL_TEXTURE0]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "GetFloatv",
        &[GL_TEXTURE_MATRIX, p],
    );
    assert_eq!(f32::from_bits(mem.read_u32(p + 48).unwrap()), 0.0);
    call(&mut gl, &mut egl, &mut mem, "ActiveTexture", &[GL_TEXTURE1]);
    call(&mut gl, &mut egl, &mut mem, "PopMatrix", &[]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "GetFloatv",
        &[GL_TEXTURE_MATRIX, p],
    );
    assert_eq!(f32::from_bits(mem.read_u32(p + 48).unwrap()), 0.5);
}

#[test]
fn depth_clear_respects_depth_write_mask() {
    let (mut gl, mut egl, id) = fixture(2, 2);
    let mut mem = memory();
    egl.surfaces.get_mut(&id).unwrap().depth.fill(0.25);
    call(&mut gl, &mut egl, &mut mem, "DepthMask", &[0]);
    call(&mut gl, &mut egl, &mut mem, "Clear", &[0x0100]);
    assert_eq!(egl.surfaces[&id].depth, vec![0.25; 4]);
}

#[test]
fn stencil_clear_preserves_masked_bits() {
    let (mut gl, mut egl, id) = fixture(2, 2);
    let mut mem = memory();
    egl.surfaces.get_mut(&id).unwrap().stencil.fill(0xaa);
    call(&mut gl, &mut egl, &mut mem, "StencilMask", &[0x0f]);
    call(&mut gl, &mut egl, &mut mem, "ClearStencil", &[0x55]);
    call(&mut gl, &mut egl, &mut mem, "Clear", &[0x0400]);
    assert_eq!(egl.surfaces[&id].stencil, vec![0xa5; 4]);
}

#[test]
fn stencil_comparison_orders_reference_before_stored_value_and_clamps_reference() {
    let (mut gl, mut egl, id) = fixture(4, 4);
    let mut mem = memory();
    egl.surfaces.get_mut(&id).unwrap().stencil.fill(5);
    call(&mut gl, &mut egl, &mut mem, "Enable", &[GL_STENCIL_TEST]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "StencilFunc",
        &[GL_LESS, 2, 0xff],
    );
    center_point(&mut gl, &mut egl, &mut mem);
    assert_eq!(egl.surfaces[&id].pixel(2, 2), [255; 4]);
    egl.surfaces.get_mut(&id).unwrap().stencil.fill(0);
    call(&mut gl, &mut egl, &mut mem, "Clear", &[0x4000]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "StencilFunc",
        &[GL_EQUAL, u32::MAX, 0xff],
    );
    center_point(&mut gl, &mut egl, &mut mem);
    assert_eq!(egl.surfaces[&id].pixel(2, 2), [255; 4]);
}

#[test]
fn default_directional_light_illuminates_a_positive_z_normal() {
    let (mut gl, mut egl, id) = fixture(4, 4);
    let mut mem = memory();
    call(&mut gl, &mut egl, &mut mem, "Enable", &[GL_LIGHTING]);
    call(&mut gl, &mut egl, &mut mem, "Enable", &[GL_LIGHT0]);
    center_point(&mut gl, &mut egl, &mut mem);
    assert_eq!(egl.surfaces[&id].pixel(2, 2), [214, 214, 214, 255]);
}

#[test]
fn nonuniform_model_scale_uses_inverse_transpose_for_normals() {
    let (mut gl, mut egl, id) = fixture(4, 4);
    let mut mem = memory();
    gl.light_model_ambient = [0.0; 4];
    gl.material.diffuse = [1.0; 4];
    gl.lights[0].position = [1.0, 0.0, 0.0, 0.0];
    call(&mut gl, &mut egl, &mut mem, "Enable", &[GL_LIGHTING]);
    call(&mut gl, &mut egl, &mut mem, "Enable", &[GL_LIGHT0]);
    call(&mut gl, &mut egl, &mut mem, "Enable", &[GL_NORMALIZE]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "Normal3f",
        &[bits(1.0), bits(1.0), 0],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "Scalef",
        &[bits(2.0), bits(1.0), bits(1.0)],
    );
    center_point(&mut gl, &mut egl, &mut mem);
    assert_eq!(egl.surfaces[&id].pixel(2, 2), [114, 114, 114, 255]);
}

#[test]
fn invalid_mag_filter_and_matrix_mode_preserve_previous_state() {
    let (mut gl, mut egl, _) = fixture(4, 4);
    let mut mem = memory();
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "BindTexture",
        &[GL_TEXTURE_2D, 1],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "TexParameteri",
        &[
            GL_TEXTURE_2D,
            GL_TEXTURE_MAG_FILTER,
            GL_LINEAR_MIPMAP_LINEAR,
        ],
    );
    assert_eq!(error(&mut gl, &mut egl, &mut mem), GL_INVALID_ENUM);
    call(&mut gl, &mut egl, &mut mem, "MatrixMode", &[GL_PROJECTION]);
    call(&mut gl, &mut egl, &mut mem, "MatrixMode", &[0xffff]);
    assert_eq!(error(&mut gl, &mut egl, &mut mem), GL_INVALID_ENUM);
    assert_eq!(gl.mode, 1);
}

#[test]
fn integer_state_queries_keep_negative_coordinates_and_full_object_names() {
    let (mut gl, mut egl, _) = fixture(4, 4);
    let mut mem = memory();
    let p = mem.alloc(16, 4).unwrap();
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "Viewport",
        &[(-7i32) as u32, (-9i32) as u32, 2, 2],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "GetIntegerv",
        &[GL_VIEWPORT, p],
    );
    assert_eq!(mem.read_u32(p).unwrap() as i32, -7);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "BindBuffer",
        &[GL_ARRAY_BUFFER, 0x12345679],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "GetIntegerv",
        &[GL_ARRAY_BUFFER_BINDING, p],
    );
    assert_eq!(mem.read_u32(p).unwrap(), 0x12345679);
}

#[test]
fn active_texture_matrix_changes_the_sampled_texel() {
    let (mut gl, mut egl, id) = fixture(4, 4);
    let mut mem = memory();
    let p = mem.alloc(8, 4).unwrap();
    mem.write_bytes(p, &[255, 0, 0, 255, 0, 255, 0, 255])
        .unwrap();
    call(&mut gl, &mut egl, &mut mem, "ActiveTexture", &[GL_TEXTURE1]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "BindTexture",
        &[GL_TEXTURE_2D, 1],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "TexImage2D",
        &[
            GL_TEXTURE_2D,
            0,
            GL_RGBA,
            2,
            1,
            0,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            p,
        ],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "TexParameteri",
        &[GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "TexParameteri",
        &[GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST],
    );
    call(&mut gl, &mut egl, &mut mem, "Enable", &[GL_TEXTURE_2D]);
    gl.tex_env_mode[1] = GL_REPLACE;
    gl.current.tex[1] = [0.125, 0.5];
    call(&mut gl, &mut egl, &mut mem, "MatrixMode", &[GL_TEXTURE]);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "Translatef",
        &[bits(0.5), 0, 0],
    );
    call(&mut gl, &mut egl, &mut mem, "ActiveTexture", &[GL_TEXTURE0]);
    call(&mut gl, &mut egl, &mut mem, "Begin", &[GL_TRIANGLES]);
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0)] {
        call(&mut gl, &mut egl, &mut mem, "Vertex2f", &[bits(x), bits(y)]);
    }
    call(&mut gl, &mut egl, &mut mem, "End", &[]);
    assert_eq!(egl.surfaces[&id].pixel(1, 1), [0, 255, 0, 255]);
}

#[test]
fn alpha_only_and_rgb_texture_replace_preserve_the_missing_channels() {
    for (format, bytes, expected) in [
        (GL_ALPHA, vec![64], [51, 102, 204, 64]),
        (GL_RGB, vec![255, 0, 0], [255, 0, 0, 127]),
    ] {
        let (mut gl, mut egl, id) = fixture(4, 4);
        let mut mem = memory();
        let p = mem.alloc(4, 4).unwrap();
        mem.write_bytes(p, &bytes).unwrap();
        call(
            &mut gl,
            &mut egl,
            &mut mem,
            "BindTexture",
            &[GL_TEXTURE_2D, 1],
        );
        call(
            &mut gl,
            &mut egl,
            &mut mem,
            "TexImage2D",
            &[
                GL_TEXTURE_2D,
                0,
                format,
                1,
                1,
                0,
                format,
                GL_UNSIGNED_BYTE,
                p,
            ],
        );
        call(&mut gl, &mut egl, &mut mem, "Enable", &[GL_TEXTURE_2D]);
        gl.tex_env_mode[0] = GL_REPLACE;
        call(
            &mut gl,
            &mut egl,
            &mut mem,
            "Color4f",
            &[bits(0.2), bits(0.4), bits(0.8), bits(0.5)],
        );
        call(&mut gl, &mut egl, &mut mem, "Begin", &[GL_TRIANGLES]);
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0)] {
            call(&mut gl, &mut egl, &mut mem, "Vertex2f", &[bits(x), bits(y)]);
        }
        call(&mut gl, &mut egl, &mut mem, "End", &[]);
        assert_eq!(
            egl.surfaces[&id].pixel(1, 1),
            expected,
            "format={format:#x}"
        );
    }
}

#[test]
fn lighting_alpha_comes_only_from_diffuse_material_and_ambient_is_attenuated() {
    let mut gl = Gles::new();
    gl.lighting = true;
    gl.material.ambient = [1.0; 4];
    gl.material.diffuse = [0.0, 0.0, 0.0, 0.25];
    gl.light_model_ambient = [0.0; 4];
    gl.lights[0].enabled = true;
    gl.lights[0].ambient = [1.0; 4];
    gl.lights[0].position = [0.0, 0.0, 1.0, 1.0];
    gl.lights[0].constant_attenuation = 4.0;
    let color = gl.shade_face(Vec3::ZERO, Vec3::Z, [1.0; 4], false);
    assert_eq!(color, [0.25; 4]);
}

#[test]
fn matrix_stack_limit_includes_the_current_matrix_and_invalid_projection_is_rejected() {
    let (mut gl, mut egl, _) = fixture(4, 4);
    let mut mem = memory();
    gl.caps.max_modelview_stack_depth = 2;
    call(&mut gl, &mut egl, &mut mem, "PushMatrix", &[]);
    assert_eq!(error(&mut gl, &mut egl, &mut mem), GL_NO_ERROR);
    call(&mut gl, &mut egl, &mut mem, "PushMatrix", &[]);
    assert_eq!(error(&mut gl, &mut egl, &mut mem), GL_STACK_OVERFLOW);
    let before = gl.matrices[0].current;
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "Frustumf",
        &[0, 0, bits(-1.0), bits(1.0), bits(1.0), bits(10.0)],
    );
    assert_eq!(error(&mut gl, &mut egl, &mut mem), GL_INVALID_VALUE);
    assert_eq!(gl.matrices[0].current, before);
}

#[test]
fn repeat_filter_blends_opposite_edges_and_nearest_zero_chooses_first_texel() {
    let mut t = Texture::white();
    t.width = 2;
    t.rgba = vec![255, 0, 0, 255, 0, 0, 255, 255];
    t.uploaded = true;
    t.min = GL_LINEAR;
    let color = t.sample(0.0, 0.5, 0.0);
    assert_eq!(color, [0.5, 0.0, 0.5, 1.0]);
    t.mag = GL_NEAREST;
    t.min = GL_NEAREST;
    assert_eq!(t.sample(0.0, 0.5, 0.0), [1.0, 0.0, 0.0, 1.0]);
}

#[test]
fn draw_arrays_rejects_negative_first_and_vbo_reads_outside_its_store() {
    let (mut gl, mut egl, id) = fixture(4, 4);
    let mut mem = memory();
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "DrawArrays",
        &[GL_POINTS, u32::MAX, 0],
    );
    assert_eq!(error(&mut gl, &mut egl, &mut mem), GL_INVALID_VALUE);
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "BindBuffer",
        &[GL_ARRAY_BUFFER, 1],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "BufferData",
        &[GL_ARRAY_BUFFER, 8, 0, 0x88e4],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "VertexPointer",
        &[4, GL_FLOAT, 0, 0],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "EnableClientState",
        &[GL_VERTEX_ARRAY],
    );
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "DrawArrays",
        &[GL_POINTS, 0, 1],
    );
    assert_eq!(error(&mut gl, &mut egl, &mut mem), GL_INVALID_OPERATION);
    assert_eq!(egl.surfaces[&id].rgba, vec![0; 64]);
}

#[test]
fn draw_elements_does_not_read_indices_when_vertex_array_is_disabled() {
    let (mut gl, mut egl, id) = fixture(4, 4);
    let mut mem = memory();
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "DrawElements",
        &[GL_POINTS, 1, GL_UNSIGNED_SHORT, 0xfffffff0],
    );
    assert_eq!(error(&mut gl, &mut egl, &mut mem), GL_NO_ERROR);
    assert_eq!(egl.surfaces[&id].rgba, vec![0; 64]);
}

#[test]
fn minification_and_magnification_filters_and_nearest_mipmap_are_distinct() {
    let mut t = Texture::white();
    t.width = 2;
    t.rgba = vec![255, 0, 0, 255, 0, 0, 255, 255];
    t.uploaded = true;
    t.min = GL_LINEAR;
    t.mag = GL_NEAREST;
    assert_eq!(t.sample(0.5, 0.5, 1.0), [0.5, 0.0, 0.5, 1.0]);
    assert_eq!(t.sample(0.5, 0.5, 0.0), [0.0, 0.0, 1.0, 1.0]);
    t.width = 4;
    t.height = 4;
    t.rgba = [255, 0, 0, 255].repeat(16);
    t.levels = vec![[0, 255, 0, 255].repeat(4), vec![0, 0, 255, 255]];
    t.min = GL_NEAREST_MIPMAP_NEAREST;
    assert_eq!(t.sample(0.5, 0.5, 0.75), [0.0, 1.0, 0.0, 1.0]);
    t.min = GL_NEAREST_MIPMAP_LINEAR;
    assert_eq!(t.sample(0.5, 0.5, 0.75), [0.25, 0.75, 0.0, 1.0]);
}

#[test]
fn generated_object_names_do_not_replace_explicitly_bound_objects() {
    let (mut gl, mut egl, _) = fixture(4, 4);
    let mut mem = memory();
    let p = mem.alloc(4, 4).unwrap();
    for (bind, target, name, generate, expected) in [
        ("BindTexture", GL_TEXTURE_2D, 1, "GenTextures", 2),
        ("BindBuffer", GL_ARRAY_BUFFER, 0x1000, "GenBuffers", 0x1001),
        (
            "BindFramebufferOES",
            GL_FRAMEBUFFER_OES,
            0x2000,
            "GenFramebuffersOES",
            0x2001,
        ),
        (
            "BindRenderbufferOES",
            GL_RENDERBUFFER_OES,
            0x3000,
            "GenRenderbuffersOES",
            0x3001,
        ),
    ] {
        call(&mut gl, &mut egl, &mut mem, bind, &[target, name]);
        call(&mut gl, &mut egl, &mut mem, generate, &[1, p]);
        assert_eq!(mem.read_u32(p).unwrap(), expected, "{generate}");
    }
}

#[test]
fn generated_texture_names_wrap_without_zero_or_existing_names() {
    let (mut gl, mut egl, _) = fixture(4, 4);
    let mut mem = memory();
    let p = mem.alloc(8, 4).unwrap();
    call(
        &mut gl,
        &mut egl,
        &mut mem,
        "BindTexture",
        &[GL_TEXTURE_2D, 1],
    );
    gl.next_texture = u32::MAX;
    call(&mut gl, &mut egl, &mut mem, "GenTextures", &[2, p]);
    assert_eq!(mem.read_u32(p).unwrap(), u32::MAX);
    assert_eq!(mem.read_u32(p + 4).unwrap(), 2);
}
