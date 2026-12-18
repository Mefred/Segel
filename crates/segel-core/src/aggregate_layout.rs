//! Derive finite aggregate storage for checking and IR verification.

use std::collections::{BTreeMap, HashSet};

use crate::{EnumType, Layout, StructType, Type, packed_fields};

pub const ENUM_PAYLOAD_OFFSET: u32 = 8;
const MAX_DEPTH: u8 = 32;
const MAX_DROP_PATHS: u32 = 1024;

#[derive(Debug)]
pub struct AggregateLayoutError {
    pub ty: Type,
    pub reason: &'static str,
}

pub struct AggregateLayouts {
    pub structures: Vec<Option<StructLayout>>,
    pub wide_enums: BTreeMap<u32, Layout>,
    pub affine_enums: Vec<u32>,
    pub owning_enums: Vec<u32>,
}

pub struct StructLayout {
    pub layout: Layout,
    pub offsets: Vec<u32>,
    pub copyable: bool,
    pub needs_drop: bool,
}

/// Number of nodes in the expanded comparison, or zero when ordinary
/// representation equality suffices. Call only after layout validation.
/// Memoize nominal types so shared payloads cannot multiply checking work.
pub fn float_equality_cost(ty: Type, structs: &[StructType], enums: &[EnumType]) -> usize {
    fn visit(
        ty: Type,
        structs: &[StructType],
        enums: &[EnumType],
        seen: &mut std::collections::HashMap<Type, (bool, usize)>,
    ) -> (bool, usize) {
        if !matches!(ty, Type::Struct(_) | Type::Enum(_)) {
            return (ty.is_float(), 1);
        }
        if let Some(&cost) = seen.get(&ty) {
            return cost;
        }
        let mut floats = false;
        let mut size = 1usize;
        let mut add = |child| {
            let (contains, count) = visit(child, structs, enums, seen);
            floats |= contains;
            size = size.saturating_add(count);
        };
        match ty {
            Type::Struct(id) => {
                for field in &structs[id as usize].fields {
                    add(field.ty);
                }
            }
            Type::Enum(id) => {
                for variant in &enums[id as usize].variants {
                    if let Some(payload) = variant.payload {
                        add(payload);
                    }
                }
            }
            _ => unreachable!(),
        }
        seen.insert(ty, (floats, size));
        (floats, size)
    }
    let (contains, nodes) = visit(ty, structs, enums, &mut Default::default());
    if contains { nodes } else { 0 }
}

pub fn aggregate_layouts<'a>(
    struct_count: usize,
    enum_count: usize,
    structs: impl Fn(u32) -> Option<&'a StructType>,
    enums: impl Fn(u32) -> Option<&'a EnumType>,
) -> Result<AggregateLayouts, AggregateLayoutError> {
    let mut resolver = Resolver {
        structs,
        enums,
        struct_states: (0..struct_count).map(|_| State::New).collect(),
        enum_states: (0..enum_count).map(|_| State::New).collect(),
    };
    let mut wide_enums = BTreeMap::new();
    let mut affine_enums = Vec::new();
    let mut owning_enums = Vec::new();
    for id in 0..struct_count as u32 {
        if (resolver.structs)(id).is_some() {
            resolver.resolve(Type::Struct(id), 0)?;
        }
    }
    for id in 0..enum_count as u32 {
        if (resolver.enums)(id).is_some() {
            let profile = resolver.resolve(Type::Enum(id), 0)?;
            if !profile.direct {
                wide_enums.insert(id, profile.layout);
            }
            if profile.drop_paths != 0 {
                owning_enums.push(id);
            }
            if !profile.copyable {
                affine_enums.push(id);
            }
        }
    }
    let structures = resolver
        .struct_states
        .into_iter()
        .map(|state| match state {
            State::Done((_, layout)) => Some(layout),
            _ => None,
        })
        .collect();
    Ok(AggregateLayouts {
        structures,
        wide_enums,
        affine_enums,
        owning_enums,
    })
}

#[derive(Clone, Copy)]
struct Shape {
    layout: Layout,
    height: u8,
    direct: bool,
    copyable: bool,
    // Bound the number of inlined release paths even for a small
    // layout with many alternatives referencing the same nested type.
    drop_paths: u32,
    tag_only: bool,
}

enum State<T> {
    New,
    Active,
    Done(T),
}

struct Resolver<Structs, Enums> {
    structs: Structs,
    enums: Enums,
    struct_states: Vec<State<(Shape, StructLayout)>>,
    enum_states: Vec<State<Shape>>,
}

impl<'a, Structs, Enums> Resolver<Structs, Enums>
where
    Structs: Fn(u32) -> Option<&'a StructType>,
    Enums: Fn(u32) -> Option<&'a EnumType>,
{
    fn resolve(&mut self, ty: Type, depth: u8) -> Result<Shape, AggregateLayoutError> {
        if depth >= MAX_DEPTH && matches!(ty, Type::Struct(_) | Type::Enum(_)) {
            return Err(AggregateLayoutError {
                ty,
                reason: "recursive or excessively deep inline storage",
            });
        }
        match ty {
            Type::Struct(id) => self.structure(id, depth),
            Type::Enum(id) => self.enumeration(id, depth),
            Type::Boxed(element) => {
                if !self.resolve(element.ty(), depth + 1)?.copyable {
                    return Err(AggregateLayoutError {
                        ty,
                        reason: "a Box payload requires copyable contents",
                    });
                }
                Ok(Shape {
                    layout: Layout::scalar(ty),
                    height: 0,
                    direct: true,
                    copyable: false,
                    drop_paths: 1,
                    tag_only: false,
                })
            }
            _ => Ok(Shape {
                layout: Layout::scalar(ty),
                height: 0,
                direct: true,
                copyable: true,
                drop_paths: 0,
                tag_only: false,
            }),
        }
    }

    fn structure(&mut self, id: u32, depth: u8) -> Result<Shape, AggregateLayoutError> {
        let error = |reason| AggregateLayoutError {
            ty: Type::Struct(id),
            reason,
        };
        let nesting = || error("recursive or excessively deep inline storage");
        let state = self
            .struct_states
            .get_mut(id as usize)
            .ok_or_else(|| error("unknown struct type"))?;
        match state {
            State::Active => return Err(nesting()),
            State::Done((shape, _)) if depth + shape.height <= MAX_DEPTH => return Ok(*shape),
            State::Done(_) => return Err(nesting()),
            State::New => *state = State::Active,
        }
        let definition = (self.structs)(id).ok_or_else(|| error("unknown struct type"))?;
        if definition.fields.len() > 64 {
            return Err(error("structs support at most 64 fields"));
        }
        let mut names = HashSet::with_capacity(definition.fields.len());
        let mut offsets = Vec::with_capacity(definition.fields.len());
        let mut layout = Layout { size: 0, align: 1 };
        let mut height = 1;
        let mut copyable = definition.copyable;
        let mut drop_paths = 0;
        for field in &definition.fields {
            if !names.insert(&field.name) {
                return Err(error("duplicate struct field"));
            }
            let nested = self.resolve(field.ty, depth + 1)?;
            copyable &= nested.copyable;
            drop_paths += nested.drop_paths;
            if drop_paths > MAX_DROP_PATHS {
                return Err(error("aggregate exceeds 1024 ownership paths"));
            }
            height = height.max(1 + nested.height);
            let (offset, next) = layout
                .append_field(nested.layout)
                .ok_or_else(|| error("struct storage size overflow"))?;
            offsets.push(offset);
            layout = next;
        }
        let layout = layout
            .finish_struct()
            .filter(|layout| layout.size <= 512)
            .ok_or_else(|| error("inline struct storage exceeds 512 bytes"))?;
        let direct = packed_fields(
            layout.size,
            definition.fields.iter().zip(offsets.iter().copied()),
        )
        .is_some();
        let shape = Shape {
            layout,
            height,
            direct,
            copyable,
            drop_paths,
            tag_only: false,
        };
        self.struct_states[id as usize] = State::Done((
            shape,
            StructLayout {
                layout,
                offsets,
                copyable,
                needs_drop: drop_paths != 0,
            },
        ));
        Ok(shape)
    }

    fn enumeration(&mut self, id: u32, depth: u8) -> Result<Shape, AggregateLayoutError> {
        let error = |reason| AggregateLayoutError {
            ty: Type::Enum(id),
            reason,
        };
        let nesting = || error("recursive or excessively deep inline storage");
        let state = self
            .enum_states
            .get_mut(id as usize)
            .ok_or_else(|| error("unknown enum type"))?;
        match state {
            State::Active => return Err(nesting()),
            State::Done(shape) if depth + shape.height <= MAX_DEPTH => return Ok(*shape),
            State::Done(_) => return Err(nesting()),
            State::New => *state = State::Active,
        }
        let definition = (self.enums)(id)
            .filter(|ty| !ty.variants.is_empty())
            .ok_or_else(|| error("enum must have a variant"))?;
        let mut payload_size = 0;
        let mut height = 1;
        let mut direct = true;
        let mut copyable = true;
        let mut tag_only = true;
        let mut drop_paths = 0;
        for ty in definition
            .variants
            .iter()
            .filter_map(|variant| variant.payload)
        {
            let nested = self.resolve(ty, depth + 1)?;
            copyable &= nested.copyable;
            drop_paths += nested.drop_paths;
            if drop_paths > MAX_DROP_PATHS {
                return Err(error("aggregate exceeds 1024 ownership paths"));
            }
            height = height.max(1 + nested.height);
            direct &= if matches!(ty, Type::Enum(_)) {
                nested.tag_only
            } else {
                nested.direct
            };
            tag_only = false;
            payload_size = payload_size.max(nested.layout.size);
        }
        let layout = if direct {
            Layout::INLINE_ENUM_STORAGE
        } else {
            let size = payload_size
                .checked_add(ENUM_PAYLOAD_OFFSET)
                .and_then(|size| size.checked_next_multiple_of(8))
                .ok_or_else(|| error("enum storage size overflow"))?;
            Layout { size, align: 8 }
        };
        let shape = Shape {
            layout,
            height,
            direct,
            copyable,
            drop_paths,
            tag_only,
        };
        self.enum_states[id as usize] = State::Done(shape);
        Ok(shape)
    }
}
