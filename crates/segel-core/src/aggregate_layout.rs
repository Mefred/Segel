//! Derive finite aggregate storage for checking and IR verification.

use std::collections::{BTreeMap, HashSet};

use crate::{EnumType, Layout, StructType, Type, packed_fields};

pub const ENUM_PAYLOAD_OFFSET: u32 = 8;
const MAX_DEPTH: u8 = 32;

#[derive(Debug)]
pub struct AggregateLayoutError {
    pub ty: Type,
    pub reason: &'static str,
}

pub struct AggregateLayouts {
    pub structures: Vec<Option<StructLayout>>,
    pub wide_enums: BTreeMap<u32, Layout>,
    pub affine_enums: Vec<u32>,
}

pub struct StructLayout {
    pub layout: Layout,
    pub offsets: Vec<u32>,
    pub copyable: bool,
    pub needs_drop: bool,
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
    })
}

#[derive(Clone, Copy)]
struct Shape {
    layout: Layout,
    height: u8,
    direct: bool,
    copyable: bool,
    needs_drop: bool,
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
                    needs_drop: true,
                    tag_only: false,
                })
            }
            _ => Ok(Shape {
                layout: Layout::scalar(ty),
                height: 0,
                direct: true,
                copyable: true,
                needs_drop: false,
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
        let mut needs_drop = false;
        for field in &definition.fields {
            if !names.insert(&field.name) {
                return Err(error("duplicate struct field"));
            }
            let nested = self.resolve(field.ty, depth + 1)?;
            copyable &= nested.copyable;
            needs_drop |= nested.needs_drop;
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
            needs_drop,
            tag_only: false,
        };
        self.struct_states[id as usize] = State::Done((
            shape,
            StructLayout {
                layout,
                offsets,
                copyable,
                needs_drop,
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
        let mut needs_drop = false;
        for ty in definition
            .variants
            .iter()
            .filter_map(|variant| variant.payload)
        {
            let nested = self.resolve(ty, depth + 1)?;
            if nested.needs_drop && !matches!(ty, Type::Boxed(_)) {
                return Err(error("an owning enum payload must be a direct Box"));
            }
            copyable &= nested.copyable;
            needs_drop |= nested.needs_drop;
            height = height.max(1 + nested.height);
            direct &= if matches!(ty, Type::Enum(_)) {
                nested.tag_only
            } else {
                nested.direct
            };
            tag_only = false;
            payload_size = payload_size.max(nested.layout.size);
        }
        if !direct && needs_drop {
            return Err(error("a Box payload requires an inline enum layout"));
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
            needs_drop,
            tag_only,
        };
        self.enum_states[id as usize] = State::Done(shape);
        Ok(shape)
    }
}
