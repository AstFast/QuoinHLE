use super::*;
use crate::abi::mp;

// Downcalls may spill below SP, so the synthetic caller needs a real stack
// frame rather than only the words occupied by its own incoming arguments.
fn call_many(rt: &mut Runtime, id: u32, this: u32, rest: &[u32]) -> Result<u32, Error> {
    let bytes = (rest.len().saturating_sub(3) * 4).next_multiple_of(8) as u32;
    let stack = rt.cpu.mem.alloc(4096 + bytes, 8).unwrap();
    let saved_sp = rt.cpu.r[13];
    rt.cpu.r[13] = stack + 4096;
    for (i, value) in rest.iter().take(3).enumerate() {
        rt.cpu.r[i + 1] = *value;
    }
    for (i, value) in rest.iter().skip(3).enumerate() {
        rt.cpu
            .mem
            .write_u32(stack + 4096 + i as u32 * 4, *value)
            .unwrap();
    }
    rt.cpu.r[0] = this;
    let answer = rt.dispatch(id, 0);
    rt.cpu.r[13] = saved_sp;
    rt.cpu.mem.free(stack);
    answer
}

fn wide(rt: &mut Runtime, text: &str) -> u32 {
    let units: Vec<_> = text.encode_utf16().chain([0]).collect();
    let ptr = rt.cpu.mem.alloc(units.len() as u32 * 2, 2).unwrap();
    for (i, c) in units.iter().enumerate() {
        rt.cpu.mem.write_u16(ptr + i as u32 * 2, *c as u32).unwrap();
    }
    ptr
}

#[test]
fn mp_framework_array_model_borrows_contiguous_items() {
    let mut rt = Runtime::new();
    let model = service(&mut rt, 0x010551c1);
    let items = rt.cpu.mem.alloc(24, 4).unwrap();
    let out = rt.cpu.mem.alloc(4, 4).unwrap();
    rt.cpu.mem.write_u32(items + 8, 17).unwrap();
    call_many(&mut rt, abi::method_id(mp::ARRAY, 7), model, &[items, 3, 8]).unwrap();
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::ARRAY, 5), model, &[]).unwrap(),
        3
    );
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::ARRAY, 6), model, &[1, out]).unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), items + 8);
    rt.cpu.mem.write_u32(items + 8, 29).unwrap();
    assert_eq!(
        rt.cpu
            .mem
            .read_u32(rt.cpu.mem.read_u32(out).unwrap())
            .unwrap(),
        29
    );
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::ARRAY, 6), model, &[3, out]).unwrap(),
        g::AEE_EBADPARM
    );
    call_many(&mut rt, abi::method_id(mp::ARRAY, 1), model, &[]).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(items + 8).unwrap(), 29);
    rt.cpu.mem.heap_audit().unwrap();
}

#[test]
fn mp_framework_tables_preserve_prefixes_and_resolve_each_name() {
    for iface in mp::INTERFACES {
        let typed = abi::iface(iface.names[0]).unwrap();
        assert_eq!(typed.methods.len(), iface.methods.len());
        assert_eq!(typed.iid, mp::iid(iface.index));
        for method in typed.methods {
            assert_eq!(method.words as usize, method.params.len());
            assert_eq!(
                abi::method_of(iface.names[0], method.name),
                Some(abi::method_id(iface.index, method.slot))
            );
        }
        assert_eq!(
            abi::iface_index(iface.names[0]),
            Some(iface.index),
            "{}",
            iface.names[0]
        );
        assert_eq!(iface.methods[0].1, "AddRef");
        assert_eq!(iface.methods[1].1, "Release");
        assert_eq!(iface.methods[2].1, "QueryInterface");
    }
    assert_eq!(
        mp::ROOT_METHODS[3..10]
            .iter()
            .map(|m| m.1)
            .collect::<Vec<_>>(),
        mp::XY_METHODS[3..10]
            .iter()
            .map(|m| m.1)
            .collect::<Vec<_>>()
    );
    assert_eq!(mp::HFONT_METHODS.len(), 7);
    assert_eq!(mp::VIDEO_METHODS.len(), 14);
    assert_eq!(abi::method(abi::method_id(mp::HFONT, 3)).unwrap().words, 10);
    assert_eq!(
        abi::method(abi::method_id(mp::TRANSITION, 4))
            .unwrap()
            .words,
        6
    );
}

#[test]
fn mp_rich_text_is_a_view_of_the_existing_text_model() {
    let mut rt = Runtime::new();
    let model = service(&mut rt, AEECLSID_TEXT_MODEL);
    let out = rt.cpu.mem.alloc(16, 4).unwrap();
    assert_eq!(
        call_many(&mut rt, abi::textmodel_id(2), model, &[mp::IID_RICH, out]).unwrap(),
        0
    );
    let rich = rt.cpu.mem.read_u32(out).unwrap();
    assert_ne!(rich, 0);
    let markup = wide(&mut rt, "A[bold]🙂乙[][[Z]");
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::RICH, 6),
            rich,
            &[markup, u32::MAX]
        )
        .unwrap(),
        0
    );
    assert_eq!(
        String::from_utf16(&rt.text_models[&model].text).unwrap(),
        "A🙂乙[Z]"
    );
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::RICH, 8), rich, &[]).unwrap(),
        1
    );
    call_many(&mut rt, abi::method_id(mp::RICH, 9), rich, &[0, out]).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), 1);
    assert_eq!(rt.cpu.mem.read_u32(out + 4).unwrap(), 3);
    let name = rt.cpu.mem.read_u32(out + 12).unwrap();
    assert_eq!(
        rt.cpu.mem.read_u16str(name, 5).unwrap(),
        "bold".encode_utf16().collect::<Vec<_>>()
    );
    let bad = wide(&mut rt, "[broken]not closed");
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::RICH, 6), rich, &[bad, u32::MAX]).unwrap(),
        g::AEE_EFAILED
    );
    assert_eq!(
        String::from_utf16(&rt.text_models[&model].text).unwrap(),
        "A🙂乙[Z]"
    );
    call_many(&mut rt, abi::textmodel_id(8), model, &[1, 4]).unwrap();
    call_many(&mut rt, abi::textmodel_id(5), model, &[0, 0]).unwrap();
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::RICH, 8), rich, &[]).unwrap(),
        0
    );
    assert_eq!(
        String::from_utf16(&rt.text_models[&model].text).unwrap(),
        "A[Z]"
    );
    assert_eq!(
        call_many(&mut rt, abi::textmodel_id(1), model, &[]).unwrap(),
        1
    );
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::RICH, 1), rich, &[]).unwrap(),
        0
    );
    assert!(rt.hle.object(model).is_none() && rt.hle.object(rich).is_none());
    rt.cpu.mem.heap_audit().unwrap();
}

#[test]
fn mp_array_notifications_include_old_and_new_sizes_and_can_be_cancelled() {
    let mut rt = Runtime::new();
    let model = service(&mut rt, 0x010551c1);
    let node = rt.cpu.mem.alloc(24, 4).unwrap();
    let result = rt.cpu.mem.alloc(16, 4).unwrap();
    let code = rt.cpu.mem.alloc(32, 4).unwrap();
    for (i, word) in [
        0xe5912000, 0xe5802000, 0xe5912010, 0xe5802004, 0xe5912014, 0xe5802008, 0xe12fff1e,
    ]
    .iter()
    .enumerate()
    {
        rt.cpu.mem.write_u32(code + i as u32 * 4, *word).unwrap();
    }
    rt.cpu
        .mem
        .write_u32(node + model_listener::PFN, code)
        .unwrap();
    rt.cpu
        .mem
        .write_u32(node + model_listener::DATA, result)
        .unwrap();
    call_many(&mut rt, abi::method_id(mp::ARRAY, 3), model, &[node]).unwrap();
    let items = rt.cpu.mem.alloc(32, 4).unwrap();
    call_many(&mut rt, abi::method_id(mp::ARRAY, 7), model, &[items, 4, 8]).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(result).unwrap(), 0x1001);
    assert_eq!(rt.cpu.mem.read_u32(result + 4).unwrap(), 0);
    assert_eq!(rt.cpu.mem.read_u32(result + 8).unwrap(), 4);
    let cancel = rt.cpu.mem.read_u32(node + model_listener::CANCEL).unwrap();
    rt.call_guest(cancel, &[node]).unwrap();
    call_many(&mut rt, abi::method_id(mp::ARRAY, 7), model, &[items, 1, 8]).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(result + 8).unwrap(), 4);
    assert_eq!(
        rt.cpu.mem.read_u32(node + model_listener::CANCEL).unwrap(),
        0
    );
}

#[test]
fn mp_widget_container_identity_parent_and_cycles() {
    let mut rt = Runtime::new();
    let root = service(&mut rt, 0x01055241);
    let child = service(&mut rt, 0x010551ed);
    let buf = rt.cpu.mem.alloc(32, 4).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::ROOT, 2),
            root,
            &[mp::IID_WIDGET, buf]
        )
        .unwrap(),
        0
    );
    let widget = rt.cpu.mem.read_u32(buf).unwrap();
    call_many(&mut rt, abi::method_id(mp::WIDGET, 7), widget, &[buf + 8]).unwrap();
    rt.cpu.mem.write_u32(buf + 16, 23).unwrap();
    rt.cpu.mem.write_u32(buf + 20, 31).unwrap();
    rt.cpu.mem.write_u32(buf + 24, 1).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::ROOT, 5),
            root,
            &[child, 1, buf + 16]
        )
        .unwrap(),
        g::AEE_EBADPARM
    );
    call_many(
        &mut rt,
        abi::method_id(mp::XY, 2),
        child,
        &[mp::IID_WIDGET, buf + 4],
    )
    .unwrap();
    let cw = rt.cpu.mem.read_u32(buf + 4).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::ROOT, 5),
            root,
            &[cw, 1, buf + 16]
        )
        .unwrap(),
        0
    );
    call_many(&mut rt, abi::method_id(mp::WIDGET, 8), cw, &[buf]).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(buf).unwrap(), root);
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::XY, 5),
            child,
            &[widget, 1, buf + 16]
        )
        .unwrap(),
        g::AEE_EBADPARM
    );
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::ROOT, 9), root, &[cw, buf]).unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(buf).unwrap(), 23);
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::ROOT, 6), root, &[cw]).unwrap(),
        0
    );
    call_many(&mut rt, abi::method_id(mp::WIDGET, 8), cw, &[buf]).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(buf).unwrap(), 0);
}

#[test]
fn mp_handler_descriptor_swaps_and_forwards_without_recursion() {
    let mut rt = Runtime::new();
    let widget = service(&mut rt, 0x010551e0);
    let desc = rt.cpu.mem.alloc(12, 4).unwrap();
    let code = rt.cpu.mem.alloc(8, 4).unwrap();
    rt.cpu.mem.write_u32(code, 0xe3a00063).unwrap();
    rt.cpu.mem.write_u32(code + 4, 0xe12fff1e).unwrap();
    rt.cpu.mem.write_u32(desc, code).unwrap();
    rt.cpu.mem.write_u32(desc + 4, 77).unwrap();
    call_many(&mut rt, abi::method_id(mp::WIDGET, 4), widget, &[desc]).unwrap();
    assert_ne!(rt.cpu.mem.read_u32(desc).unwrap(), code);
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::WIDGET, 3),
            widget,
            &[0x701, 0, 0]
        )
        .unwrap(),
        99
    );
    let base = rt.cpu.mem.read_u32(desc).unwrap();
    let context = rt.cpu.mem.read_u32(desc + 4).unwrap();
    let result = rt.cpu.mem.alloc(4, 4).unwrap();
    assert_eq!(
        rt.call_guest(base, &[context, 0x701, 0, result]).unwrap(),
        1
    );
    assert_eq!(rt.cpu.mem.read_u8(result).unwrap(), 0);
    call_many(&mut rt, abi::method_id(mp::WIDGET, 4), widget, &[desc]).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(desc).unwrap(), code);
}

#[test]
fn mp_text_layout_tracks_utf16_lines_and_surrogate_carets() {
    let mut rt = Runtime::new();
    let model = service(&mut rt, AEECLSID_TEXT_MODEL);
    let layout = service(&mut rt, 0x0103bd08);
    let input = wide(&mut rt, "A🙂\r\n乙Z");
    let buf = rt.cpu.mem.alloc(24, 4).unwrap();
    call_many(&mut rt, abi::textmodel_id(5), model, &[input, u32::MAX]).unwrap();
    rt.cpu.mem.write_u32(buf, 200).unwrap();
    rt.cpu.mem.write_u32(buf + 4, 200).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::LAYOUT, 5),
            layout,
            &[model, buf, 0x10000000]
        )
        .unwrap(),
        0
    );
    call_many(
        &mut rt,
        abi::method_id(mp::LAYOUT, 7),
        layout,
        &[buf, buf + 8],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(buf + 8).unwrap(), 2);
    call_many(
        &mut rt,
        abi::method_id(mp::LAYOUT, 9),
        layout,
        &[1, buf + 12],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(buf + 12).unwrap(), 5);
    call_many(
        &mut rt,
        abi::method_id(mp::LAYOUT, 11),
        layout,
        &[1, 3, buf + 12],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(buf + 12).unwrap(), 3);
    call_many(
        &mut rt,
        abi::method_id(mp::LAYOUT, 11),
        layout,
        &[3, 2, buf + 12],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(buf + 12).unwrap(), 1);
    for (index, movement, expected) in [(3, 3, 5), (5, 2, 3)] {
        call_many(
            &mut rt,
            abi::method_id(mp::LAYOUT, 11),
            layout,
            &[index, movement, buf + 12],
        )
        .unwrap();
        assert_eq!(rt.cpu.mem.read_u32(buf + 12).unwrap(), expected);
    }
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::LAYOUT, 8),
            layout,
            &[100, buf + 12]
        )
        .unwrap(),
        g::AEE_EBADPARM
    );
}

#[test]
fn mp_text_layout_paints_only_the_selected_run_background() {
    let mut rt = Runtime::new();
    let model = service(&mut rt, AEECLSID_TEXT_MODEL);
    let layout = service(&mut rt, 0x0103bd08);
    let text = wide(&mut rt, "AAA");
    let p = rt.cpu.mem.alloc(32, 4).unwrap();
    call_many(&mut rt, abi::textmodel_id(5), model, &[text, 3]).unwrap();
    call_many(&mut rt, abi::textmodel_id(8), model, &[1, 2]).unwrap();
    rt.cpu.mem.write_u32(p, 40).unwrap();
    rt.cpu.mem.write_u32(p + 4, 20).unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::LAYOUT, 5),
        layout,
        &[model, p, 0],
    )
    .unwrap();
    let canvas = service(&mut rt, crate::canvas::CLSID_DISPLAYCANVAS);
    let bitmap = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 40, 20, 16)
        .unwrap();
    rt.cpu
        .mem
        .write_u32(canvas + crate::canvas::BITMAP_OFF, bitmap)
        .unwrap();
    rt.write_canvas_clip(canvas, crate::canvas::Clip::whole(40, 20))
        .unwrap();
    crate::display::Rect::new(0, 0, 40, 20)
        .write(&mut rt.cpu.mem, p + 8)
        .unwrap();
    rt.display
        .fill_rect(&mut rt.cpu.mem, bitmap, p + 8, 0xffff, g::AEE_RO_COPY)
        .unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::LAYOUT, 6),
        layout,
        &[canvas, 0, 0],
    )
    .unwrap();
    call_many(&mut rt, abi::method_id(mp::LAYOUT, 10), layout, &[1, p + 8]).unwrap();
    let caret = crate::display::Rect::read(&rt.cpu.mem, p + 8).unwrap();
    let y = caret.dy as u32 - 1;
    rt.display
        .get_pixel(&mut rt.cpu.mem, bitmap, caret.x as u32, y, p + 24)
        .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(p + 24).unwrap(), 0);
    rt.display
        .get_pixel(&mut rt.cpu.mem, bitmap, 0, y, p + 24)
        .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(p + 24).unwrap(), 0xffff);
}

#[test]
fn mp_typeface_copies_memory_and_hfont_retains_its_foundry() {
    let mut rt = Runtime::new();
    let foundry = service(&mut rt, 0x01035156);
    let bytes = crate::makebbf::encode(
        &[crate::makebbf::Cell {
            ch: 65,
            width: 8,
            ink: vec![true; 64],
        }],
        8,
        2,
        0,
    );
    let data = rt.cpu.mem.alloc(bytes.len() as u32, 4).unwrap();
    rt.cpu.mem.write_bytes(data, &bytes).unwrap();
    let out = rt.cpu.mem.alloc(24, 4).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::TYPEFACE, 4),
            foundry,
            &[data, bytes.len() as u32, 16, out]
        )
        .unwrap(),
        0
    );
    let font = rt.cpu.mem.read_u32(out).unwrap();
    rt.cpu.mem.free(data);
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::TYPEFACE, 1), foundry, &[]).unwrap(),
        1
    );
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::HFONT, 5), font, &[out, 4]).unwrap(),
        0
    );
    assert_eq!(
        rt.cpu.mem.read_u16(out).unwrap() + rt.cpu.mem.read_u16(out + 2).unwrap(),
        16
    );
    let text = wide(&mut rt, "AA");
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::HFONT, 4),
            font,
            &[text, 2, g::IFONT_MAXWIDTH, out + 4, out + 8]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(out + 4).unwrap(), 2);
    assert_eq!(rt.cpu.mem.read_u32(out + 8).unwrap(), 32);
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::HFONT, 6),
            font,
            &[0x801, 0x1010, 3]
        )
        .unwrap(),
        1
    );
    call_many(
        &mut rt,
        abi::method_id(mp::HFONT, 4),
        font,
        &[text, 2, g::IFONT_MAXWIDTH, out + 4, out + 8],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(out + 8).unwrap(), 35);
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::HFONT, 1), font, &[]).unwrap(),
        0
    );
    assert!(rt.hle.object(foundry).is_none());
}

fn mp_bar(entries: &[(u16, u16, &[u8])]) -> Vec<u8> {
    let count = entries.len();
    let offsets = 32 + count * 8;
    let data = offsets + (count + 1) * 4;
    let size = entries.iter().map(|r| r.2.len()).sum::<usize>();
    let mut bytes = vec![0u8; data + size];
    bytes[..8].copy_from_slice(&[0x11, 0, 1, 0, 1, 0, count as u8, 0]);
    for (i, word) in [32, count * 8, offsets, count, data, size]
        .iter()
        .enumerate()
    {
        bytes[8 + i * 4..12 + i * 4].copy_from_slice(&(*word as u32).to_le_bytes());
    }
    let mut at = data;
    for (i, (kind, id, body)) in entries.iter().enumerate() {
        let map = 32 + i * 8;
        bytes[map..map + 2].copy_from_slice(&kind.to_le_bytes());
        bytes[map + 2..map + 4].copy_from_slice(&id.to_le_bytes());
        bytes[map + 6..map + 8].copy_from_slice(&(i as u16).to_le_bytes());
        bytes[offsets + i * 4..offsets + i * 4 + 4].copy_from_slice(&(at as u32).to_le_bytes());
        bytes[at..at + body.len()].copy_from_slice(body);
        at += body.len();
    }
    bytes[offsets + count * 4..offsets + count * 4 + 4].copy_from_slice(&(at as u32).to_le_bytes());
    bytes
}

#[test]
fn mp_resfile_search_paths_named_ids_and_sources_survive_close() {
    let mut rt = Runtime::new();
    let object = service(&mut rt, 0x0105522f);
    let mut tree = Vec::new();
    for word in [1u32, 2, 0x50000000, 9, 0, 0] {
        tree.extend_from_slice(&word.to_le_bytes());
    }
    tree.extend_from_slice(b"Item\0");
    rt.volume.mount_memory(&[
        ("one.bar".into(), mp_bar(&[(0x5000, 2, b"override")])),
        (
            "two.bar".into(),
            mp_bar(&[(0x5000, 9, b"payload"), (0x5001, 0, &tree)]),
        ),
    ]);
    let filename = rt.cpu.mem.alloc(32, 4).unwrap();
    rt.cpu
        .mem
        .write_bytes(filename, b"one.bar;two.bar\0")
        .unwrap();
    let out = rt.cpu.mem.alloc(32, 4).unwrap();
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::RESFILE, 3), object, &[filename]).unwrap(),
        0
    );
    let path = rt.cpu.mem.alloc(8, 4).unwrap();
    rt.cpu.mem.write_bytes(path, b"Item\0").unwrap();
    let varargs = rt.cpu.mem.alloc(12, 4).unwrap();
    rt.cpu.mem.write_u32(varargs, varargs + 4).unwrap();
    rt.cpu.mem.write_u32(varargs + 4, path).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::RESFILE, 8),
            object,
            &[0x5000, out, varargs]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), 0x00010009);
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::RESFILE, 5),
            object,
            &[0x10009, 0x5000, u32::MAX, out + 4]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(out + 4).unwrap(), 7);
    rt.cpu.mem.write_u32(out + 4, 2).unwrap();
    rt.cpu.mem.write_u32(out + 8, 0x55555555).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::RESFILE, 5),
            object,
            &[0x10009, 0x5000, out + 8, out + 4]
        )
        .unwrap(),
        g::AEE_EBUFFERTOOSMALL
    );
    assert_eq!(rt.cpu.mem.read_u32(out + 8).unwrap(), 0x55555555);
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::RESFILE, 6),
            object,
            &[0x10009, 0x5000, out]
        )
        .unwrap(),
        0
    );
    let source = rt.cpu.mem.read_u32(out).unwrap();
    call_many(&mut rt, abi::method_id(mp::RESFILE, 4), object, &[]).unwrap();
    let table = rt.cpu.mem.read_u32(source).unwrap();
    let read = rt.cpu.mem.read_u32(table + 12).unwrap();
    assert_eq!(rt.call_guest(read, &[source, out + 8, 7]).unwrap(), 7);
    assert_eq!(rt.cpu.mem.read_bytes(out + 8, 7).unwrap(), b"payload");
    let release = rt.cpu.mem.read_u32(table + 4).unwrap();
    rt.call_guest(release, &[source]).unwrap();
    rt.cpu.mem.heap_audit().unwrap();
}

#[test]
fn mp_resfile_preserves_an_empty_encoded_string_resource() {
    let mut rt = Runtime::new();
    let object = service(&mut rt, 0x0105522f);
    rt.volume
        .mount_memory(&[("text.bar".into(), mp_bar(&[(1, 1, &[2])]))]);
    let p = rt.cpu.mem.alloc(32, 4).unwrap();
    rt.cpu.mem.write_bytes(p, b"text.bar\0").unwrap();
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::RESFILE, 3), object, &[p]).unwrap(),
        0
    );
    rt.cpu.mem.write_u32(p + 16, 4).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::RESFILE, 5),
            object,
            &[1, 1, p + 20, p + 16]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(p + 16).unwrap(), 1);
    assert_eq!(rt.cpu.mem.read_u8(p + 20).unwrap(), 2);
}

#[test]
fn mp_transition_real_and_frame_steps_change_the_target_and_reset() {
    let mut rt = Runtime::new();
    let widget = service(&mut rt, 0x010551e0);
    let transition = service(&mut rt, 0x0106f9ec);
    let p = rt.cpu.mem.alloc(32, 4).unwrap();
    for (i, v) in [10, 20, 110, 220].iter().enumerate() {
        rt.cpu.mem.write_u32(p + i as u32 * 4, *v).unwrap();
    }
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::TRANSITION, 3),
            transition,
            &[0x1015952, 0, 0, widget]
        )
        .unwrap(),
        0
    );
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::TRANSITION, 3),
            transition,
            &[0x1070f5d, p, 4, 0]
        )
        .unwrap(),
        0
    );
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::TRANSITION, 5),
            transition,
            &[1500, p + 16]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(p + 16).unwrap(), 2);
    call_many(&mut rt, abi::method_id(mp::WIDGET, 6), widget, &[p + 20]).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(p + 20).unwrap(), 60);
    assert_eq!(rt.cpu.mem.read_u32(p + 24).unwrap(), 120);
    call_many(
        &mut rt,
        abi::method_id(mp::TRANSITION, 5),
        transition,
        &[3000, p + 16],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(p + 16).unwrap(), 1);
    call_many(&mut rt, abi::method_id(mp::TRANSITION, 6), transition, &[]).unwrap();
    rt.cpu.mem.write_u32(p + 16, 1).unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::TRANSITION, 3),
        transition,
        &[0x1070f56, p + 16, 1, 0],
    )
    .unwrap();
    rt.cpu.mem.write_u32(p + 16, 2).unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::TRANSITION, 3),
        transition,
        &[0x1070f53, p + 16, 1, 0],
    )
    .unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::TRANSITION, 5),
        transition,
        &[999999, p + 16],
    )
    .unwrap();
    call_many(&mut rt, abi::method_id(mp::WIDGET, 6), widget, &[p + 20]).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(p + 20).unwrap(), 60);
    call_many(
        &mut rt,
        abi::method_id(mp::TRANSITION, 5),
        transition,
        &[0, p + 16],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(p + 16).unwrap(), 1);
}

#[test]
fn mp_widget_get_model_returns_an_owned_reference() {
    let mut rt = Runtime::new();
    let widget = service(&mut rt, 0x010551e0);
    let p = rt.cpu.mem.alloc(4, 4).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::WIDGET, 12),
            widget,
            &[AEEIID_IVALUEMODEL, p]
        )
        .unwrap(),
        0
    );
    let model = rt.cpu.mem.read_u32(p).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(model + 4).unwrap(), 2);
    let table = rt.cpu.mem.read_u32(model).unwrap();
    let release = rt.cpu.mem.read_u32(table + 4).unwrap();
    assert_eq!(rt.call_guest(release, &[model]).unwrap(), 1);
    call_many(&mut rt, abi::method_id(mp::WIDGET, 1), widget, &[]).unwrap();
    assert!(rt.hle.object(model).is_none());
}

#[test]
fn mp_widget_fade_composites_pixels_and_restores_canvas_clip() {
    let mut rt = Runtime::new();
    let widget = service(&mut rt, 0x010551e0);
    let canvas = service(&mut rt, crate::canvas::CLSID_DISPLAYCANVAS);
    let bitmap = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 4, 4, 16)
        .unwrap();
    let p = rt.cpu.mem.alloc(32, 4).unwrap();
    rt.cpu
        .mem
        .write_u32(canvas + crate::canvas::BITMAP_OFF, bitmap)
        .unwrap();
    rt.write_canvas_clip(canvas, crate::canvas::Clip::whole(4, 4))
        .unwrap();
    rt.cpu.mem.write_u32(p, 4).unwrap();
    rt.cpu.mem.write_u32(p + 4, 4).unwrap();
    call_many(&mut rt, abi::method_id(mp::WIDGET, 7), widget, &[p]).unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 3),
        widget,
        &[0x801, 0x150, 0],
    )
    .unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 3),
        widget,
        &[0x801, 0x130, crate::device::make_rgb(255, 0, 0)],
    )
    .unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 3),
        widget,
        &[0x801, 0x157, 127],
    )
    .unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 10),
        widget,
        &[canvas, 0, 0],
    )
    .unwrap();
    rt.display
        .get_pixel(&mut rt.cpu.mem, bitmap, 1, 1, p)
        .unwrap();
    let pixel = rt.cpu.mem.read_u32(p).unwrap();
    let (red, green, blue) = crate::device::split_rgb(crate::display::native_to_rgb(pixel));
    assert!((120..=140).contains(&red));
    assert_eq!((green, blue), (0, 0));
    assert_eq!(
        rt.read_canvas_clip(canvas).unwrap(),
        crate::canvas::Clip::whole(4, 4)
    );
    rt.cpu.mem.heap_audit().unwrap();
}

#[test]
fn mp_media_video_factory_exposes_real_media_state() {
    let mut rt = Runtime::new();
    let video = service(&mut rt, g::AEECLSID_MEDIAMPEG4);
    let out = rt.cpu.mem.alloc(16, 4).unwrap();
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::VIDEO, 13), video, &[out]).unwrap(),
        g::MM_STATE_IDLE
    );
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::VIDEO, 2),
            video,
            &[g::AEEIID_IMedia, out]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(out).unwrap(), video);
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::VIDEO, 6), video, &[]).unwrap(),
        g::AEE_EBADSTATE
    );
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::VIDEO, 12), video, &[]).unwrap(),
        g::AEE_EBADSTATE
    );
}

#[test]
fn mp_grid_distributes_remaining_space_and_keeps_null_axes_unchanged() {
    let mut rt = Runtime::new();
    let grid = service(&mut rt, 0x010551cc);
    let a = service(&mut rt, 0x010551e0);
    let b = service(&mut rt, 0x010551e0);
    let p = rt.cpu.mem.alloc(96, 4).unwrap();
    for (i, v) in [1, 40, 4, 6, 8, 1, 2, 3, 8, 2, 2, 3].iter().enumerate() {
        rt.cpu.mem.write_u16(p + i as u32 * 2, *v).unwrap();
    }
    rt.cpu.mem.write_u16(p + 24, 1).unwrap();
    rt.cpu.mem.write_u16(p + 26, 2).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::GRID, 9),
            grid,
            &[p, p + 24, p + 8, p + 26]
        )
        .unwrap(),
        0
    );
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::GRID, 9),
            grid,
            &[0, 0xfffffff0, 0, 0xfffffff0]
        )
        .unwrap(),
        g::AEE_EFAILED
    );
    call_many(
        &mut rt,
        abi::method_id(mp::GRID, 2),
        grid,
        &[mp::IID_WIDGET, p + 28],
    )
    .unwrap();
    let widget = rt.cpu.mem.read_u32(p + 28).unwrap();
    rt.cpu.mem.write_u32(p + 32, 310).unwrap();
    rt.cpu.mem.write_u32(p + 36, 50).unwrap();
    call_many(&mut rt, abi::method_id(mp::WIDGET, 7), widget, &[p + 32]).unwrap();
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::GRID, 5), grid, &[a, 1, 0]).unwrap(),
        0
    );
    assert_eq!(
        call_many(&mut rt, abi::method_id(mp::GRID, 5), grid, &[b, 1, 0]).unwrap(),
        0
    );
    call_many(&mut rt, abi::method_id(mp::WIDGET, 6), a, &[p + 40]).unwrap();
    call_many(&mut rt, abi::method_id(mp::WIDGET, 6), b, &[p + 48]).unwrap();
    assert_eq!(rt.cpu.mem.read_u32(p + 40).unwrap(), 100);
    assert_eq!(rt.cpu.mem.read_u32(p + 48).unwrap(), 200);
    assert_eq!(rt.cpu.mem.read_u32(p + 44).unwrap(), 40);
    rt.cpu.mem.write_u16(p + 24, 1).unwrap();
    rt.cpu.mem.write_u16(p + 26, 2).unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::GRID, 8),
        grid,
        &[p + 56, p + 24, p + 64, p + 26],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u16(p + 56).unwrap(), 1);
    assert_eq!(rt.cpu.mem.read_u16(p + 66).unwrap(), 1);
}

#[test]
fn mp_text_widget_edits_its_model_and_password_draws_the_mask() {
    let mut rt = Runtime::new();
    let widget = service(&mut rt, 0x010551e6);
    let p = rt.cpu.mem.alloc(64, 4).unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 12),
        widget,
        &[AEEIID_ITEXTMODEL, p],
    )
    .unwrap();
    let model = rt.cpu.mem.read_u32(p).unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 3),
        widget,
        &[0x700, 1, 0],
    )
    .unwrap();
    for c in [65, 0x4e59] {
        assert_eq!(
            call_many(
                &mut rt,
                abi::method_id(mp::WIDGET, 3),
                widget,
                &[g::EVT_CHAR, c, 0]
            )
            .unwrap(),
            1
        );
    }
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 3),
        widget,
        &[g::EVT_KEY, g::AVK_LEFT, 0],
    )
    .unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 3),
        widget,
        &[g::EVT_KEY, g::AVK_CLR, 0],
    )
    .unwrap();
    assert_eq!(rt.text_models[&model].text, vec![0x4e59]);
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 3),
        widget,
        &[0x700, 0, 0],
    )
    .unwrap();
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 3),
        widget,
        &[0x801, 0x153, 4],
    )
    .unwrap();
    let comparison = service(&mut rt, 0x010551e6);
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 12),
        comparison,
        &[AEEIID_ITEXTMODEL, p + 4],
    )
    .unwrap();
    let other = rt.cpu.mem.read_u32(p + 4).unwrap();
    let mask = wide(&mut rt, "*");
    call_many(&mut rt, abi::textmodel_id(5), other, &[mask, 1]).unwrap();
    let mut pictures = Vec::new();
    for object in [widget, comparison] {
        let canvas = service(&mut rt, crate::canvas::CLSID_DISPLAYCANVAS);
        let bitmap = rt
            .display
            .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 80, 30, 16)
            .unwrap();
        rt.cpu
            .mem
            .write_u32(canvas + crate::canvas::BITMAP_OFF, bitmap)
            .unwrap();
        rt.write_canvas_clip(canvas, crate::canvas::Clip::whole(80, 30))
            .unwrap();
        rt.cpu.mem.write_u32(p + 8, 80).unwrap();
        rt.cpu.mem.write_u32(p + 12, 30).unwrap();
        call_many(&mut rt, abi::method_id(mp::WIDGET, 7), object, &[p + 8]).unwrap();
        call_many(
            &mut rt,
            abi::method_id(mp::WIDGET, 10),
            object,
            &[canvas, 0, 0],
        )
        .unwrap();
        let b = rt.display.bitmap(bitmap).unwrap();
        pictures.push(
            rt.cpu
                .mem
                .read_bytes(b.px, (b.pitch as usize) * b.height as usize)
                .unwrap(),
        );
    }
    assert_eq!(pictures[0], pictures[1]);
    assert_eq!(rt.text_models[&model].text, vec![0x4e59]);
    rt.cpu.mem.heap_audit().unwrap();
}

#[test]
fn mp_transition_tweens_are_real_curves_and_support_negative_ranges() {
    let mut rt = Runtime::new();
    let p = rt.cpu.mem.alloc(4, 4).unwrap();
    for (class, expected) in [(0x010ac7e5, 100), (0x010ac7e6, 300), (0x010ac7e7, 200)] {
        let tween = service(&mut rt, class);
        assert_eq!(
            call_many(
                &mut rt,
                abi::method_id(mp::TWEEN, 3),
                tween,
                &[50, 100, 400, p]
            )
            .unwrap(),
            0
        );
        assert_eq!(rt.cpu.mem.read_u32(p).unwrap(), expected);
        call_many(
            &mut rt,
            abi::method_id(mp::TWEEN, 3),
            tween,
            &[100, 100, (-400i32) as u32, p],
        )
        .unwrap();
        assert_eq!(rt.cpu.mem.read_u32(p).unwrap() as i32, -400);
    }
}

#[test]
fn mp_hfont_color_override_defaults_to_caller_and_blends_rgba() {
    let mut rt = Runtime::new();
    let foundry = service(&mut rt, 0x01035156);
    let bytes = crate::makebbf::encode(
        &[crate::makebbf::Cell {
            ch: 65,
            width: 8,
            ink: vec![true; 64],
        }],
        8,
        2,
        0,
    );
    let data = rt.cpu.mem.alloc(bytes.len() as u32, 4).unwrap();
    rt.cpu.mem.write_bytes(data, &bytes).unwrap();
    let p = rt.cpu.mem.alloc(32, 4).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::TYPEFACE, 4),
            foundry,
            &[data, bytes.len() as u32, 8, p]
        )
        .unwrap(),
        0
    );
    let font = rt.cpu.mem.read_u32(p).unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::HFONT, 6),
            font,
            &[0x800, 0x1004, p + 4]
        )
        .unwrap(),
        1
    );
    assert_eq!(rt.cpu.mem.read_u32(p + 4).unwrap(), 0);
    let text = wide(&mut rt, "AA");
    let bitmap = rt
        .display
        .new_bitmap(&mut rt.cpu.mem, &mut rt.hle, 24, 8, 16)
        .unwrap();
    crate::display::Rect::new(0, 0, 24, 8)
        .write(&mut rt.cpu.mem, p + 8)
        .unwrap();
    for spacing in [0, 2] {
        call_many(
            &mut rt,
            abi::method_id(mp::HFONT, 6),
            font,
            &[0x801, 0x1010, spacing],
        )
        .unwrap();
        for (rgba, expected) in [(0x0000ffff, 0xf800), (0, 0x001f), (0x0000ff80, 0xfbef)] {
            assert_eq!(
                call_many(
                    &mut rt,
                    abi::method_id(mp::HFONT, 6),
                    font,
                    &[0x801, 0x1004, rgba]
                )
                .unwrap(),
                1
            );
            rt.display
                .fill_rect(&mut rt.cpu.mem, bitmap, p + 8, 0xffff, g::AEE_RO_COPY)
                .unwrap();
            assert_eq!(
                call_many(
                    &mut rt,
                    abi::method_id(mp::HFONT, 3),
                    font,
                    &[
                        bitmap,
                        0,
                        0,
                        text,
                        2,
                        0x001f,
                        0xffff,
                        0,
                        g::IFONT_DRAW_TRANSPARENT
                    ]
                )
                .unwrap(),
                0
            );
            rt.display
                .get_pixel(&mut rt.cpu.mem, bitmap, 0, 0, p + 4)
                .unwrap();
            assert_eq!(
                rt.cpu.mem.read_u32(p + 4).unwrap(),
                expected,
                "rgba={rgba:08x} spacing={spacing}"
            );
        }
    }
}

fn transition_set(rt: &mut Runtime, object: u32, prop: u32, values: &[u32], target: u32) {
    let p = rt
        .cpu
        .mem
        .alloc((values.len() as u32 * 4).max(4), 4)
        .unwrap();
    for (i, v) in values.iter().enumerate() {
        rt.cpu.mem.write_u32(p + i as u32 * 4, *v).unwrap();
    }
    assert_eq!(
        call_many(
            rt,
            abi::method_id(mp::TRANSITION, 3),
            object,
            &[
                prop,
                if values.is_empty() { 0 } else { p },
                values.len() as u32,
                target
            ]
        )
        .unwrap(),
        0
    );
    rt.cpu.mem.free(p);
}

#[test]
fn mp_transition_scroller_stops_before_reversing_and_uses_its_tween() {
    let mut rt = Runtime::new();
    let widget = service(&mut rt, 0x010551e0);
    let p = rt.cpu.mem.alloc(8, 4).unwrap();
    for tweened in [false, true] {
        let transition = service(&mut rt, 0x01071964);
        transition_set(&mut rt, transition, 0x1015952, &[], widget);
        transition_set(&mut rt, transition, 0x1070f5d, &[10, (-2i32) as u32, 2], 0);
        if tweened {
            let tween = service(&mut rt, 0x010ac7e5);
            transition_set(&mut rt, transition, 0x10ac7eb, &[], tween);
        }
        call_many(
            &mut rt,
            abi::method_id(mp::WIDGET, 3),
            widget,
            &[0x801, 0x155, 0],
        )
        .unwrap();
        for (offset, expected, status) in [
            (30, if tweened { 1 } else { 9 }, 2),
            (150, 25, 1),
            (300, 25, 1),
        ] {
            assert_eq!(
                call_many(
                    &mut rt,
                    abi::method_id(mp::TRANSITION, 5),
                    transition,
                    &[offset, p]
                )
                .unwrap(),
                0
            );
            assert_eq!(rt.cpu.mem.read_u32(p).unwrap(), status);
            call_many(
                &mut rt,
                abi::method_id(mp::WIDGET, 3),
                widget,
                &[0x800, 0x155, p + 4],
            )
            .unwrap();
            assert_eq!(rt.cpu.mem.read_u32(p + 4).unwrap(), expected);
        }
    }
}

#[test]
fn mp_transition_interference_stop_preserves_external_fade_change() {
    let mut rt = Runtime::new();
    let widget = service(&mut rt, 0x010551e0);
    let transition = service(&mut rt, 0x0106f266);
    let p = rt.cpu.mem.alloc(8, 4).unwrap();
    transition_set(&mut rt, transition, 0x1015952, &[], widget);
    transition_set(&mut rt, transition, 0x1070f5d, &[0, 200], 0);
    transition_set(&mut rt, transition, 0x10afa71, &[2], 0);
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::TRANSITION, 5),
            transition,
            &[1500, p]
        )
        .unwrap(),
        0
    );
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 3),
        widget,
        &[0x801, 0x157, 77],
    )
    .unwrap();
    assert_eq!(
        call_many(
            &mut rt,
            abi::method_id(mp::TRANSITION, 5),
            transition,
            &[1800, p]
        )
        .unwrap(),
        0
    );
    assert_eq!(rt.cpu.mem.read_u32(p).unwrap(), 1);
    call_many(
        &mut rt,
        abi::method_id(mp::WIDGET, 3),
        widget,
        &[0x800, 0x157, p + 4],
    )
    .unwrap();
    assert_eq!(rt.cpu.mem.read_u32(p + 4).unwrap(), 77);
}

#[test]
fn mp_transition_tween_rejects_times_outside_its_interval() {
    let mut rt = Runtime::new();
    let tween = service(&mut rt, 0x010ac7e5);
    let p = rt.cpu.mem.alloc(4, 4).unwrap();
    for current in [101, u32::MAX] {
        assert_eq!(
            call_many(
                &mut rt,
                abi::method_id(mp::TWEEN, 3),
                tween,
                &[current, 100, 400, p]
            )
            .unwrap(),
            g::AEE_EBADPARM
        );
    }
}
