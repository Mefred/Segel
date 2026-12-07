//! Resolve finite inline record layouts before checking executable bodies.

use std::collections::HashSet;

use segel_core::{Layout, RecordType, Span, Type};

use crate::{Diagnostic, Result};

pub(crate) fn finish(records: &mut [RecordType]) -> Result<()> {
    if records.len() > 4096 {
        return Err(error("too many record declarations"));
    }
    for record in records.iter_mut() {
        record.align = 0;
    }
    let mut active = vec![false; records.len()];
    let mut heights = vec![0; records.len()];
    for id in 0..records.len() {
        layout_record(id, records, &mut active, &mut heights, 0)?;
    }
    Ok(())
}

pub(super) fn layout(records: &[RecordType], ty: Type) -> Layout {
    let Type::Record(id) = ty else {
        return Layout::scalar(ty);
    };
    let record = &records[id as usize];
    Layout {
        size: record.size,
        align: record.align,
    }
}

fn layout_record(
    id: usize,
    records: &mut [RecordType],
    active: &mut [bool],
    heights: &mut [usize],
    depth: usize,
) -> Result<Layout> {
    let Some(record) = records.get(id) else {
        return Err(error("unknown record type"));
    };
    if depth >= 32 || active[id] {
        return Err(error(format!(
            "record `{}` has recursive or excessively deep inline storage",
            record.name
        )));
    }
    if record.align != 0 {
        if depth + heights[id] > 32 {
            return Err(error("record exceeds maximum inline nesting"));
        }
        return Ok(layout(records, Type::Record(id as u32)));
    }
    if record.fields.len() > 64 {
        return Err(error("records support at most 64 fields"));
    }
    let mut names = HashSet::new();
    if record
        .fields
        .iter()
        .any(|field| !names.insert(field.name.as_str()))
    {
        return Err(error(format!(
            "duplicate field in record `{}`",
            record.name
        )));
    }
    active[id] = true;
    let mut size = 0_u32;
    let mut align = 1_u32;
    let mut height = 1;
    for index in 0..records[id].fields.len() {
        let field = records[id].fields[index].ty;
        let member = match field {
            Type::Record(id) => {
                let member = layout_record(id as usize, records, active, heights, depth + 1)?;
                height = height.max(1 + heights[id as usize]);
                member
            }
            Type::Enum(_) => {
                return Err(error(
                    "inline record fields must be primitive scalars or records",
                ));
            }
            _ => Layout::scalar(field),
        };
        size = size.next_multiple_of(member.align);
        records[id].fields[index].offset = size;
        size += member.size;
        align = align.max(member.align);
        if size > 512 {
            return Err(error("inline record storage exceeds 512 bytes"));
        }
    }
    let size = size.max(1).next_multiple_of(align);
    records[id].size = size;
    records[id].align = align;
    heights[id] = height;
    active[id] = false;
    Ok(Layout { size, align })
}

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("S0125", Span::default(), message)
}
