//! Resolve finite inline struct layouts before checking executable bodies.

use std::collections::HashSet;

use segel_core::{Layout, Span, StructType, Type};

use crate::{Diagnostic, Result};

pub(crate) fn finish(structs: &mut [StructType]) -> Result<()> {
    if structs.len() > 4096 {
        return Err(error("too many struct declarations"));
    }
    for structure in structs.iter_mut() {
        structure.align = 0;
    }
    let mut active = vec![false; structs.len()];
    let mut heights = vec![0; structs.len()];
    for id in 0..structs.len() {
        layout_struct(id, structs, &mut active, &mut heights, 0)?;
    }
    Ok(())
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

fn layout_struct(
    id: usize,
    structs: &mut [StructType],
    active: &mut [bool],
    heights: &mut [usize],
    depth: usize,
) -> Result<Layout> {
    let Some(structure) = structs.get(id) else {
        return Err(error("unknown struct type"));
    };
    if depth >= 32 || active[id] {
        return Err(error(format!(
            "struct `{}` has recursive or excessively deep inline storage",
            structure.name
        )));
    }
    if structure.align != 0 {
        if depth + heights[id] > 32 {
            return Err(error("struct exceeds maximum inline nesting"));
        }
        return Ok(layout(structs, Type::Struct(id as u32)));
    }
    if structure.fields.len() > 64 {
        return Err(error("structs support at most 64 fields"));
    }
    let mut names = HashSet::new();
    if structure
        .fields
        .iter()
        .any(|field| !names.insert(field.name.as_str()))
    {
        return Err(error(format!(
            "duplicate field in struct `{}`",
            structure.name
        )));
    }
    active[id] = true;
    let mut layout = Layout { size: 0, align: 1 };
    let mut height = 1;
    for index in 0..structs[id].fields.len() {
        let field = structs[id].fields[index].ty;
        let member = match field {
            Type::Struct(id) => {
                let member = layout_struct(id as usize, structs, active, heights, depth + 1)?;
                if !structs[id as usize].copyable {
                    return Err(error(
                        "non-copyable struct fields require partial move tracking",
                    ));
                }
                height = height.max(1 + heights[id as usize]);
                member
            }
            Type::Enum(_) => {
                return Err(error(
                    "inline struct fields must be primitive scalars or structs",
                ));
            }
            _ => Layout::scalar(field),
        };
        let (offset, next) = layout
            .append_field(member)
            .ok_or_else(|| error("struct layout overflow"))?;
        structs[id].fields[index].offset = offset;
        layout = next;
        if layout.size > 512 {
            return Err(error("inline struct storage exceeds 512 bytes"));
        }
    }
    let layout = layout
        .finish_struct()
        .ok_or_else(|| error("struct layout overflow"))?;
    structs[id].size = layout.size;
    structs[id].align = layout.align;
    heights[id] = height;
    active[id] = false;
    Ok(layout)
}

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("S0125", Span::default(), message)
}
