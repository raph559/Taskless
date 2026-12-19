//! Minimal safe wrapper over the Performance Data Helper API.

use windows::Win32::System::Performance::*;
use windows::core::{HSTRING, PCWSTR};

const PDH_MORE_DATA: u32 = 0x8000_07D2;
const ERROR_SUCCESS: u32 = 0;
const PDH_FMT_NOCAP100: u32 = 0x8000;

pub struct Query {
    handle: PDH_HQUERY,
}

#[derive(Clone, Copy)]
pub struct Counter {
    handle: PDH_HCOUNTER,
}

impl Query {
    pub fn new() -> Option<Self> {
        let mut handle = PDH_HQUERY::default();
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) };
        (status == ERROR_SUCCESS).then_some(Self { handle })
    }

    /// Adds a counter by its English path, so it works on any UI language.
    pub fn add(&self, path: &str) -> Option<Counter> {
        let mut handle = PDH_HCOUNTER::default();
        let path = HSTRING::from(path);
        let status = unsafe { PdhAddEnglishCounterW(self.handle, &path, 0, &mut handle) };
        (status == ERROR_SUCCESS).then_some(Counter { handle })
    }

    pub fn collect(&self) -> bool {
        unsafe { PdhCollectQueryData(self.handle) == ERROR_SUCCESS }
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe {
            let _ = PdhCloseQuery(self.handle);
        }
    }
}

impl Counter {
    pub fn value(&self) -> Option<f64> {
        let mut value = PDH_FMT_COUNTERVALUE::default();
        let status = unsafe {
            PdhGetFormattedCounterValue(
                self.handle,
                PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOCAP100),
                None,
                &mut value,
            )
        };
        if status != ERROR_SUCCESS || !valid(value.CStatus) {
            return None;
        }
        Some(unsafe { value.Anonymous.doubleValue })
    }

    /// Reads every instance of a wildcard counter as `(instance, value)`.
    pub fn array(&self) -> Vec<(String, f64)> {
        let mut size = 0u32;
        let mut count = 0u32;
        let format = PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOCAP100);
        let status = unsafe {
            PdhGetFormattedCounterArrayW(self.handle, format, &mut size, &mut count, None)
        };
        if status != PDH_MORE_DATA || size == 0 {
            return Vec::new();
        }
        // The buffer holds the item array followed by the instance names.
        let words = (size as usize).div_ceil(size_of::<u64>());
        let mut buf = vec![0u64; words];
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let status = unsafe {
            PdhGetFormattedCounterArrayW(self.handle, format, &mut size, &mut count, Some(items))
        };
        if status != ERROR_SUCCESS {
            return Vec::new();
        }
        let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
        items
            .iter()
            .filter(|i| valid(i.FmtValue.CStatus))
            .filter_map(|i| {
                let name = unsafe { i.szName.to_string() }.ok()?;
                Some((name, unsafe { i.FmtValue.Anonymous.doubleValue }))
            })
            .collect()
    }
}

/// `PDH_CSTATUS_VALID_DATA` (0) or `PDH_CSTATUS_NEW_DATA` (1).
fn valid(status: u32) -> bool {
    status <= 1
}
