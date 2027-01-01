//! Application-facing MP framework tables. Existing dispatch indices stay stable.
use super::HostIface;
use super::{IfaceInfo, MethodInfo};
use std::sync::OnceLock;

pub const WIDGET: usize = 0x3ee;
pub const HANDLER: usize = 0x3ed;
pub const CONTAINER: usize = 0x3ec;
pub const XY: usize = 0x3eb;
pub const GRID: usize = 0x3ea;
pub const ROOT: usize = 0x3e9;
pub const RICH: usize = 0x3e8;
pub const LAYOUT: usize = 0x3e7;
pub const ARRAY: usize = 0x3e6;
pub const HFONT: usize = 0x3e5;
pub const TYPEFACE: usize = 0x3e4;
pub const RESFILE: usize = 0x3e3;
pub const VIDEO: usize = 0x3e2;
pub const TRANSITION: usize = 0x3e1;
pub const TWEEN: usize = 0x3e0;

pub const IID_WIDGET: u32 = 0x01015952;
pub const IID_HANDLER: u32 = 0x01015956;
pub const IID_CONTAINER: u32 = 0x01015932;
pub const IID_XY: u32 = 0x01015954;
pub const IID_GRID: u32 = 0x01030226;
pub const IID_ROOT: u32 = 0x0102ec16;
pub const IID_RICH: u32 = 0x0103969b;
pub const IID_LAYOUT: u32 = 0x0103bd09;
pub const IID_ARRAY: u32 = 0x0101590b;
pub const IID_HFONT: u32 = 0x0102ef8e;
pub const IID_TYPEFACE: u32 = 0x010340cb;
pub const IID_RESFILE: u32 = 0x0102ec58;
pub const IID_VIDEO: u32 = 0x01038655;
pub const IID_TRANSITION: u32 = 0x0106f260;
pub const IID_TWEEN: u32 = 0x010ac84a;

macro_rules! methods {
    ($constant:ident, $iface:literal, [$($method:literal),* $(,)?]) => {
        pub const $constant: &[(&str, &str)] = &[
            ("IQI", "AddRef"), ("IQI", "Release"), ("IQI", "QueryInterface"),
            $(($iface, $method)),*
        ];
    };
}
methods!(
    WIDGET_METHODS,
    "IWidget",
    [
        "HandleEvent",
        "SetHandler",
        "GetPreferredExtent",
        "GetExtent",
        "SetExtent",
        "GetParent",
        "SetParent",
        "Draw",
        "IntersectOpaque",
        "GetModel",
        "SetModel"
    ]
);
methods!(HANDLER_METHODS, "IHandler", ["HandleEvent", "SetHandler"]);
methods!(
    CONTAINER_METHODS,
    "IContainer",
    ["Invalidate", "Locate", "Insert", "Remove", "GetWidget"]
);
methods!(
    XY_METHODS,
    "IXYContainer",
    [
        "Invalidate",
        "Locate",
        "Insert",
        "Remove",
        "GetWidget",
        "SetPos",
        "GetPos"
    ]
);
methods!(
    GRID_METHODS,
    "IGridContainer",
    [
        "Invalidate",
        "Locate",
        "Insert",
        "Remove",
        "GetWidget",
        "GetGridDescriptors",
        "SetGridDescriptors",
        "GetVisibility",
        "SetVisibility"
    ]
);
methods!(
    ROOT_METHODS,
    "IRootContainer",
    [
        "Invalidate",
        "Locate",
        "Insert",
        "Remove",
        "GetWidget",
        "SetPos",
        "GetPos",
        "SetCanvas",
        "GetCanvas"
    ]
);
methods!(
    RICH_METHODS,
    "IRichTextModel",
    [
        "AddListener",
        "Notify",
        "GetMarkupText",
        "SetMarkupText",
        "TagsAdd",
        "TagsSize",
        "TagsGetAt",
        "TagsDeleteAt",
        "TagsDeleteAll"
    ]
);
methods!(
    LAYOUT_METHODS,
    "ITextLayout",
    [
        "HandleEvent",
        "GetPreferredExtent",
        "Layout",
        "Draw",
        "GetLayoutSize",
        "GetLineFromIndex",
        "GetLineStartIndex",
        "GetCaretInfo",
        "GetCaretAfterMove",
        "ComputeScrollOffset"
    ]
);
methods!(
    ARRAY_METHODS,
    "IArrayModel",
    ["AddListener", "Notify", "Size", "GetAt", "SetItems"]
);
methods!(
    HFONT_METHODS,
    "IHFont",
    ["DrawText", "MeasureText", "GetInfo", "HandleEvent"]
);
methods!(
    TYPEFACE_METHODS,
    "ITypeface",
    [
        "NewFontFromFile",
        "NewFontFromMemory",
        "NewFontFromClassID",
        "NewFontFromMimeType"
    ]
);
methods!(
    RESFILE_METHODS,
    "IResFile",
    [
        "Open",
        "Close",
        "Get",
        "GetSource",
        "GetObject",
        "GetNamedIdV",
        "GetNamedV",
        "GetNamedObjectV",
        "GetNamedSourceV",
        "GetNamedChildrenV",
        "GetNamedTypeV"
    ]
);
methods!(
    VIDEO_METHODS,
    "IMediaVideo",
    [
        "RegisterNotify",
        "SetMediaParm",
        "GetMediaParm",
        "Play",
        "Record",
        "Stop",
        "Seek",
        "Pause",
        "Resume",
        "GetTotalTime",
        "GetState"
    ]
);
methods!(
    TRANSITION_METHODS,
    "ITransition2",
    ["SetProperty", "GetProperty", "Step", "Reset"]
);
methods!(TWEEN_METHODS, "ITransition2Tween", ["TweenValue"]);

pub const fn owns(index: usize) -> bool {
    index >= TWEEN && index <= WIDGET
}
pub const fn iid(index: usize) -> u32 {
    match index {
        WIDGET => IID_WIDGET,
        HANDLER => IID_HANDLER,
        CONTAINER => IID_CONTAINER,
        XY => IID_XY,
        GRID => IID_GRID,
        ROOT => IID_ROOT,
        RICH => IID_RICH,
        LAYOUT => IID_LAYOUT,
        ARRAY => IID_ARRAY,
        HFONT => IID_HFONT,
        TYPEFACE => IID_TYPEFACE,
        RESFILE => IID_RESFILE,
        VIDEO => IID_VIDEO,
        TRANSITION => IID_TRANSITION,
        TWEEN => IID_TWEEN,
        _ => 0,
    }
}

pub const INTERFACES: &[HostIface] = &[
    HostIface {
        index: WIDGET,
        names: &["IWidget"],
        methods: WIDGET_METHODS,
    },
    HostIface {
        index: HANDLER,
        names: &["IHandler"],
        methods: HANDLER_METHODS,
    },
    HostIface {
        index: CONTAINER,
        names: &["IContainer"],
        methods: CONTAINER_METHODS,
    },
    HostIface {
        index: XY,
        names: &["IXYContainer"],
        methods: XY_METHODS,
    },
    HostIface {
        index: GRID,
        names: &["IGridContainer"],
        methods: GRID_METHODS,
    },
    HostIface {
        index: ROOT,
        names: &["IRootContainer"],
        methods: ROOT_METHODS,
    },
    HostIface {
        index: RICH,
        names: &["IRichTextModel"],
        methods: RICH_METHODS,
    },
    HostIface {
        index: LAYOUT,
        names: &["ITextLayout"],
        methods: LAYOUT_METHODS,
    },
    HostIface {
        index: ARRAY,
        names: &["IArrayModel"],
        methods: ARRAY_METHODS,
    },
    HostIface {
        index: HFONT,
        names: &["IHFont"],
        methods: HFONT_METHODS,
    },
    HostIface {
        index: TYPEFACE,
        names: &["ITypeface"],
        methods: TYPEFACE_METHODS,
    },
    HostIface {
        index: RESFILE,
        names: &["IResFile"],
        methods: RESFILE_METHODS,
    },
    HostIface {
        index: VIDEO,
        names: &["IMediaVideo"],
        methods: VIDEO_METHODS,
    },
    HostIface {
        index: TRANSITION,
        names: &["ITransition2"],
        methods: TRANSITION_METHODS,
    },
    HostIface {
        index: TWEEN,
        names: &["ITransition2Tween"],
        methods: TWEEN_METHODS,
    },
];

fn signature(index: usize, slot: u32) -> Option<(&'static str, &'static [&'static str])> {
    let answer = match slot {
        0 | 1 => ("uint32", &["void*"][..]),
        2 => ("int", &["void*", "AEEIID", "void**"][..]),
        _ => match (index, slot) {
            (WIDGET | HANDLER | LAYOUT, 3) | (HFONT, 6) => {
                ("boolean", &["void*", "AEEEvent", "uint16", "uint32"][..])
            }
            (WIDGET | HANDLER, 4) => ("void", &["void*", "HandlerDesc*"][..]),
            (WIDGET, 5..=7) => ("void", &["void*", "WidgetExtent*"][..]),
            (WIDGET, 8) => ("void", &["void*", "IContainer**"][..]),
            (WIDGET, 9) => ("void", &["void*", "IContainer*"][..]),
            (WIDGET, 10) => ("void", &["void*", "ICanvas*", "int", "int"][..]),
            (WIDGET, 11) => ("boolean", &["void*", "AEERect*", "const AEERect*"][..]),
            (WIDGET, 12) => ("int", &["void*", "AEECLSID", "IModel**"][..]),
            (WIDGET, 13) => ("int", &["void*", "IModel*"][..]),
            (CONTAINER | XY | GRID | ROOT, 3) => (
                "void",
                &["void*", "IWidget*", "const AEERect*", "uint32"][..],
            ),
            (CONTAINER | XY | GRID | ROOT, 4) => (
                "int",
                &["void*", "IWidget*", "IContainer**", "AEERect*"][..],
            ),
            (CONTAINER | XY | GRID | ROOT, 5) | (XY | ROOT, 8) | (GRID, 11) => {
                ("int", &["void*", "IWidget*", "IWidget*", "const void*"][..])
            }
            (CONTAINER | XY | GRID | ROOT, 6) => ("int", &["void*", "IWidget*"][..]),
            (CONTAINER | XY | GRID | ROOT, 7) => {
                ("IWidget*", &["void*", "IWidget*", "boolean", "boolean"][..])
            }
            (XY | ROOT, 9) => ("int", &["void*", "IWidget*", "WidgetPos*"][..]),
            (GRID, 8) => (
                "void",
                &[
                    "void*",
                    "GridDescriptor*",
                    "uint16*",
                    "GridDescriptor*",
                    "uint16*",
                ][..],
            ),
            (GRID, 9) => (
                "int",
                &[
                    "void*",
                    "GridDescriptor*",
                    "uint16*",
                    "GridDescriptor*",
                    "uint16*",
                ][..],
            ),
            (GRID, 10) => ("int", &["void*", "IWidget*", "boolean*"][..]),
            (ROOT, 10) => ("void", &["void*", "ICanvas*", "const AEERect*"][..]),
            (ROOT, 11) => ("int", &["void*", "ICanvas**", "AEERect*"][..]),
            (ARRAY | RICH, 3) => ("int", &["void*", "ModelListener*"][..]),
            (ARRAY | RICH, 4) => ("void", &["void*", "ModelEvent*"][..]),
            (ARRAY, 5) | (RICH, 8) => ("int", &["void*"][..]),
            (ARRAY, 6) => ("int", &["void*", "int", "void**"][..]),
            (ARRAY, 7) => ("void", &["void*", "void*", "int", "uint16"][..]),
            (RICH, 5) => ("int", &["void*", "AECHAR*", "int*"][..]),
            (RICH, 6) => ("int", &["void*", "const AECHAR*", "int"][..]),
            (RICH, 7) => ("int", &["void*", "const Tag*"][..]),
            (RICH, 9) => ("int", &["void*", "int", "Tag*"][..]),
            (RICH, 10) => ("void", &["void*", "int"][..]),
            (RICH, 11) => ("void", &["void*"][..]),
            (LAYOUT, 4) => ("int", &["void*", "IModel*", "uint32", "WidgetExtent*"][..]),
            (LAYOUT, 5) => ("int", &["void*", "IModel*", "WidgetExtent*", "uint32"][..]),
            (LAYOUT, 6) => ("int", &["void*", "ICanvas*", "int", "int"][..]),
            (LAYOUT, 7) => ("int", &["void*", "WidgetExtent*", "int*"][..]),
            (LAYOUT, 8 | 9) => ("int", &["void*", "int", "int*"][..]),
            (LAYOUT, 10) => ("int", &["void*", "int", "AEERect*"][..]),
            (LAYOUT, 11) => ("int", &["void*", "int", "int", "int*"][..]),
            (LAYOUT, 12) => ("int", &["void*", "int", "int", "int"][..]),
            (HFONT, 3) => (
                "int",
                &[
                    "void*",
                    "IBitmap*",
                    "int",
                    "int",
                    "const AECHAR*",
                    "int",
                    "NativeColor",
                    "NativeColor",
                    "const AEERect*",
                    "uint32",
                ][..],
            ),
            (HFONT, 4) => (
                "int",
                &["void*", "const AECHAR*", "int", "int", "int*", "int*"][..],
            ),
            (HFONT, 5) => ("int", &["void*", "AEEFontInfo*", "int"][..]),
            (TYPEFACE, 3) => (
                "int",
                &["void*", "const char*", "int", "int", "int", "IHFont**"][..],
            ),
            (TYPEFACE, 4) => (
                "int",
                &["void*", "const void*", "int", "int", "IHFont**"][..],
            ),
            (TYPEFACE, 5) => ("int", &["void*", "AEECLSID", "int", "IHFont**"][..]),
            (TYPEFACE, 6) => ("int", &["void*", "const char*", "int", "IHFont**"][..]),
            (RESFILE, 3) => ("int", &["void*", "const char*"][..]),
            (RESFILE, 4) => ("void", &["void*"][..]),
            (RESFILE, 5) => (
                "int",
                &["void*", "uint32", "uint16", "void*", "uint32*"][..],
            ),
            (RESFILE, 6) => ("int", &["void*", "uint32", "uint16", "ISource**"][..]),
            (RESFILE, 7) => ("int", &["void*", "uint32", "AEECLSID", "void**"][..]),
            (RESFILE, 8) => ("int", &["void*", "uint16", "uint32*", "VaListPtrType"][..]),
            (RESFILE, 9) => (
                "int",
                &["void*", "uint16", "void*", "uint32*", "VaListPtrType"][..],
            ),
            (RESFILE, 10) => ("int", &["void*", "AEECLSID", "void**", "VaListPtrType"][..]),
            (RESFILE, 11) => (
                "int",
                &["void*", "uint16", "ISource**", "VaListPtrType"][..],
            ),
            (RESFILE, 12) => (
                "int",
                &["void*", "void*", "uint32*", "uint32*", "VaListPtrType"][..],
            ),
            (RESFILE, 13) => ("int", &["void*", "uint16*", "VaListPtrType"][..]),
            (VIDEO, 3) => ("int", &["void*", "PFNMEDIANOTIFY", "void*"][..]),
            (VIDEO, 4) => ("int", &["void*", "int", "int32", "int32"][..]),
            (VIDEO, 5) => ("int", &["void*", "int", "int32*", "int32*"][..]),
            (VIDEO, 6..=8 | 10..=12) => ("int", &["void*"][..]),
            (VIDEO, 9) => ("int", &["void*", "AEEMediaSeek", "int32"][..]),
            (VIDEO, 13) => ("AEEMediaState", &["void*", "boolean*"][..]),
            (TRANSITION, 3) => (
                "int",
                &["void*", "AEECLSID", "const int*", "int", "IQI*"][..],
            ),
            (TRANSITION, 4) => (
                "int",
                &["void*", "AEECLSID", "int*", "int", "int*", "IQI**"][..],
            ),
            (TRANSITION, 5) => ("int", &["void*", "int", "int*"][..]),
            (TRANSITION, 6) => ("int", &["void*"][..]),
            (TWEEN, 3) => ("int", &["void*", "int", "int", "int", "int*"][..]),
            _ => return None,
        },
    };
    Some(answer)
}

fn metadata() -> &'static [IfaceInfo] {
    static TABLE: OnceLock<Vec<IfaceInfo>> = OnceLock::new();
    TABLE.get_or_init(|| {
        INTERFACES
            .iter()
            .map(|interface| {
                let methods = interface
                    .methods
                    .iter()
                    .enumerate()
                    .map(|(slot, (base, name))| {
                        let (ret, params) =
                            signature(interface.index, slot as u32).expect("MP method signature");
                        MethodInfo {
                            name,
                            base,
                            slot: slot as u32,
                            ret,
                            params,
                            words: params.len() as u8,
                        }
                    })
                    .collect::<Vec<_>>()
                    .into_boxed_slice();
                let base = match interface.index {
                    WIDGET => "IHandler",
                    XY | GRID => "IContainer",
                    ROOT => "IXYContainer",
                    RICH => "IModel",
                    ARRAY => "IListModel",
                    HFONT => "IFont",
                    VIDEO => "IMedia",
                    _ => "IQI",
                };
                IfaceInfo {
                    name: interface.names[0],
                    base,
                    declared_in: "MP framework",
                    iid: iid(interface.index),
                    methods: Box::leak(methods),
                }
            })
            .collect()
    })
}

pub(super) fn info(index: usize) -> Option<&'static IfaceInfo> {
    owns(index).then(|| &metadata()[WIDGET - index])
}
pub(super) fn info_named(name: &str) -> Option<&'static IfaceInfo> {
    metadata().iter().find(|i| i.name == name)
}
