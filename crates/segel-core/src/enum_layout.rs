//! Derive the private native representation from finite checked types.

use std::collections::{BTreeMap, HashMap};

use crate::{EnumType, Layout, StructType, Type};

pub const ENUM_PAYLOAD_OFFSET: u32 = 8;
const MAX_DEPTH: u8 = 32;

#[derive(Debug)]
pub struct EnumLayoutError {
    pub id: u32,
    pub reason: &'static str,
}

pub struct EnumLayouts {
    pub wide: BTreeMap<u32, Layout>,
    pub affine: Vec<u32>,
}

/// Small sums keep their payload and discriminant words. A wide sum stores
/// an eight-byte tag followed by the largest payload, rounded to eight bytes.
pub fn enum_layouts<'a>(
    count: usize,
    enums: impl Fn(u32) -> Option<&'a EnumType>,
    structs: impl Fn(u32) -> Option<&'a StructType>,
) -> Result<EnumLayouts, EnumLayoutError> {
    let mut resolver = Resolver {
        enums,
        structs,
        states: vec![State::New; count],
        struct_heights: HashMap::new(),
    };
    let mut wide = BTreeMap::new();
    let mut affine = Vec::new();
    for id in 0..count as u32 {
        if (resolver.enums)(id).is_none() {
            continue;
        }
        let profile = resolver.resolve(id, 0)?;
        if let Some(layout) = profile.wide {
            wide.insert(id, layout);
        }
        if profile.affine {
            affine.push(id);
        }
    }
    Ok(EnumLayouts { wide, affine })
}

#[derive(Clone, Copy)]
struct Profile {
    wide: Option<Layout>,
    tag_only: bool,
    height: u8,
    affine: bool,
}

#[derive(Clone, Copy)]
enum State {
    New,
    Active,
    Done(Profile),
}

struct Resolver<Enums, Structs> {
    enums: Enums,
    structs: Structs,
    states: Vec<State>,
    struct_heights: HashMap<u32, u8>,
}

impl<'a, Enums, Structs> Resolver<Enums, Structs>
where
    Enums: Fn(u32) -> Option<&'a EnumType>,
    Structs: Fn(u32) -> Option<&'a StructType>,
{
    fn resolve(&mut self, id: u32, depth: u8) -> Result<Profile, EnumLayoutError> {
        let error = |reason| EnumLayoutError { id, reason };
        let nesting = || error("recursive or excessively deep enum storage");
        if depth >= MAX_DEPTH {
            return Err(nesting());
        }
        let Some(state) = self.states.get_mut(id as usize) else {
            return Err(error("unknown enum payload type"));
        };
        match *state {
            State::Active => return Err(nesting()),
            State::Done(profile) if depth + profile.height <= MAX_DEPTH => return Ok(profile),
            State::Done(_) => return Err(nesting()),
            State::New => *state = State::Active,
        }
        let definition = (self.enums)(id)
            .filter(|definition| !definition.variants.is_empty())
            .ok_or_else(|| error("enum must have a variant"))?;
        let mut tag_only = true;
        let mut indirect = false;
        let mut size = 0;
        let mut height = 1;
        let mut affine = false;
        for payload in definition
            .variants
            .iter()
            .filter_map(|variant| variant.payload)
        {
            tag_only = false;
            let payload_size = match payload {
                Type::Struct(payload) => {
                    let structure = (self.structs)(payload)
                        .ok_or_else(|| error("unknown struct payload type"))?;
                    let nested = self.struct_height(payload, depth + 1).map_err(error)?;
                    height = height.max(1 + nested);
                    indirect |= structure.packed_size().is_none();
                    affine |= !structure.copyable;
                    structure.size
                }
                Type::Enum(payload) => {
                    let nested = self.resolve(payload, depth + 1)?;
                    height = height.max(1 + nested.height);
                    indirect |= !nested.tag_only;
                    affine |= nested.affine;
                    nested.wide.unwrap_or(Layout::INLINE_ENUM_STORAGE).size
                }
                _ => Layout::scalar(payload).size,
            };
            size = size.max(payload_size);
        }
        let wide = if indirect {
            let size = size
                .checked_add(ENUM_PAYLOAD_OFFSET)
                .and_then(|size| size.checked_next_multiple_of(8))
                .ok_or_else(|| error("enum storage size overflow"))?;
            Some(Layout { size, align: 8 })
        } else {
            None
        };
        let profile = Profile {
            wide,
            tag_only,
            height,
            affine,
        };
        self.states[id as usize] = State::Done(profile);
        Ok(profile)
    }

    fn struct_height(&mut self, id: u32, depth: u8) -> Result<u8, &'static str> {
        let nesting = "recursive or excessively deep enum storage";
        if depth >= MAX_DEPTH {
            return Err(nesting);
        }
        if let Some(&height) = self.struct_heights.get(&id) {
            return (depth + height <= MAX_DEPTH)
                .then_some(height)
                .ok_or(nesting);
        }
        let structure = (self.structs)(id).ok_or("unknown struct payload type")?;
        let mut height = 1;
        for field in &structure.fields {
            if let Type::Struct(member) = field.ty {
                height = height.max(1 + self.struct_height(member, depth + 1)?);
            }
        }
        self.struct_heights.insert(id, height);
        Ok(height)
    }
}
