use std::collections::BTreeMap;

use super::ExecResult;

/// The high bit separates allocated buffers from frame offsets. The low
/// 32 bits hold a byte offset and the remaining bits identify the buffer.
/// Identifiers are never reassigned during an invocation.
const HEAP_ADDRESS: u64 = 1 << 63;

#[derive(Default)]
pub(super) struct Heap {
    regions: BTreeMap<u32, Vec<u8>>,
    next: u32,
    used: u64,
}

impl Heap {
    pub fn contains_address(address: u64) -> bool {
        address & HEAP_ADDRESS != 0
    }

    pub fn base(address: u64) -> u64 {
        address & !u64::from(u32::MAX)
    }

    pub fn allocate(&mut self, size: usize) -> Result<Option<u64>, ExecResult> {
        if self.next >= (HEAP_ADDRESS >> 32) as u32 {
            return Err(ExecResult::MemoryLimitExceeded);
        }
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(size).is_err() {
            return Ok(None);
        }
        bytes.resize(size, 0);
        let region = self.next;
        self.next += 1;
        self.regions.insert(region, bytes);
        self.used += size as u64;
        Ok(Some(HEAP_ADDRESS | (u64::from(region) << 32)))
    }

    pub fn release(&mut self, address: u64) -> usize {
        if address == 0 {
            return 0;
        }
        debug_assert!(Self::contains_address(address) && address as u32 == 0);
        let released = self
            .regions
            .remove(&Self::region(address))
            .map_or(0, |bytes| bytes.len());
        self.used -= released as u64;
        released
    }

    pub fn fits_budget(&self, bytes: u64, budget: Option<u64>) -> bool {
        budget.is_none_or(|budget| bytes <= budget - self.used)
    }

    fn region(address: u64) -> u32 {
        ((address & !HEAP_ADDRESS) >> 32) as u32
    }

    pub fn region_bytes_mut(&mut self, address: u64, size: usize) -> &mut [u8] {
        let offset = address as u32 as usize;
        let region = self
            .regions
            .get_mut(&Self::region(address))
            .expect("verified live allocation");
        &mut region[offset..offset + size]
    }

    pub fn bytes_mut<'a>(
        &'a mut self,
        frames: &'a mut [u8],
        address: u64,
        size: usize,
    ) -> &'a mut [u8] {
        if Self::contains_address(address) {
            self.region_bytes_mut(address, size)
        } else {
            let offset = address as usize;
            &mut frames[offset..offset + size]
        }
    }
}
