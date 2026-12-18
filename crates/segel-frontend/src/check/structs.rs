//! Resolve aggregate layouts before checking executable bodies.

use std::collections::BTreeMap;

use segel_core::{EnumType, Layout, Span, StructType, Type, aggregate_layouts};

use crate::{Diagnostic, Result};

pub(crate) fn finish(structs: &mut [StructType]) -> Result<()> {
    finish_layouts(structs, &mut []).map(drop)
}

pub(crate) fn finish_layouts(
    structs: &mut [StructType],
    enums: &mut [EnumType],
) -> Result<BTreeMap<u32, Layout>> {
    if structs.len() > 4096 {
        return Err(Diagnostic::new(
            "S0125",
            Span::default(),
            "too many struct declarations",
        ));
    }
    let layouts = aggregate_layouts(
        structs.len(),
        enums.len(),
        |id| structs.get(id as usize),
        |id| enums.get(id as usize),
    )
    .map_err(|error| {
        let (code, kind, name) = match error.ty {
            Type::Struct(id) => (
                "S0125",
                "struct",
                structs.get(id as usize).map(|ty| ty.name.as_str()),
            ),
            Type::Enum(id) => (
                "S0004",
                "enum",
                enums.get(id as usize).map(|ty| ty.name.as_str()),
            ),
            Type::Boxed(_) => ("S0115", "owning value", Some("Box")),
            _ => unreachable!("layout errors refer to aggregate declarations"),
        };
        let name = name.unwrap_or("<unknown>");
        Diagnostic::new(
            code,
            Span::default(),
            format!("{kind} `{name}`: {}", error.reason),
        )
    })?;
    for (ty, computed) in structs.iter_mut().zip(layouts.structures) {
        let computed = computed.expect("every source struct has a layout");
        ty.copyable = computed.copyable;
        ty.needs_drop = computed.needs_drop;
        ty.size = computed.layout.size;
        ty.align = computed.layout.align;
        for (field, offset) in ty.fields.iter_mut().zip(computed.offsets) {
            field.offset = offset;
        }
    }
    for id in layouts.owning_enums {
        enums[id as usize].needs_drop = true;
    }
    for id in layouts.affine_enums {
        enums[id as usize].copyable = false;
    }
    Ok(layouts.wide_enums)
}

pub(super) fn layout(structs: &[StructType], ty: Type) -> Layout {
    let Type::Struct(id) = ty else {
        return Layout::scalar(ty);
    };
    let structure = &structs[id as usize];
    Layout {
        size: structure.size,
        align: structure.align,
    }
}
