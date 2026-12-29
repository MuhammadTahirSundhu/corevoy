#![allow(unsafe_code)] // Windows performance counters
//! Counters are added with their English names, so they work in every Windows language.
use windows::{core::HSTRING, Win32::System::Performance::*};

pub struct Query(PDH_HQUERY);
pub struct Counter(PDH_HCOUNTER);
// SAFETY: PDH handles belong to the process and PDH locks each query itself.
unsafe impl Send for Query {}
unsafe impl Send for Counter {}

impl Query {
    pub fn open() -> Option<Self> {
        let mut q = PDH_HQUERY::default();
        // SAFETY: valid out pointer.
        (unsafe { PdhOpenQueryW(None, 0, &mut q) } == 0).then_some(Self(q))
    }
    /// None = this Windows does not have the counter.
    pub fn add(&self, path: &str) -> Option<Counter> {
        let mut c = PDH_HCOUNTER::default();
        // SAFETY: open query, valid text and out pointer.
        (unsafe { PdhAddEnglishCounterW(self.0, &HSTRING::from(path), 0, &mut c) } == 0).then_some(Counter(c))
    }
    pub fn collect(&self) {
        // SAFETY: open query. An error leaves old data, whose status is checked on reading.
        unsafe { PdhCollectQueryData(self.0) };
    }
    pub fn value(&self, c: &Counter) -> Option<f64> {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: counter of this open query, valid out pointer.
        (unsafe { PdhGetFormattedCounterValue(c.0, PDH_FMT(PDH_FMT_DOUBLE.0 | NOCAP), None, &mut v) } == 0).then_some(())?;
        number(&v)
    }
    /// All instances of a `(*)` counter, names in lower case.
    pub fn values(&self, c: &Counter) -> Vec<(String, f64)> {
        const ITEM: usize = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        let fmt = PDH_FMT(PDH_FMT_DOUBLE.0 | NOCAP);
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: asks only for the size.
        if unsafe { PdhGetFormattedCounterArrayW(c.0, fmt, &mut size, &mut count, None) } != PDH_MORE_DATA { return vec![]; }
        let mut buf = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (size as usize).div_ceil(ITEM)];
        size = (buf.len() * ITEM) as u32;
        // SAFETY: `buf` is aligned and `size` bytes long.
        if unsafe { PdhGetFormattedCounterArrayW(c.0, fmt, &mut size, &mut count, Some(buf.as_mut_ptr())) } != 0 { return vec![]; }
        buf.iter().take(count as usize).filter_map(|i| {
            // SAFETY: PDH filled `count` items; the names point into `buf`.
            let name = unsafe { i.szName.to_string() }.ok()?;
            Some((name.to_lowercase(), number(&i.FmtValue)?))
        }).collect()
    }
}
/// PDH_FMT_NOCAP100: `% Processor Performance` is above 100 in turbo.
const NOCAP: u32 = 0x8000;
fn number(v: &PDH_FMT_COUNTERVALUE) -> Option<f64> {
    if v.CStatus != PDH_CSTATUS_VALID_DATA && v.CStatus != PDH_CSTATUS_NEW_DATA { return None; }
    // SAFETY: we asked for PDH_FMT_DOUBLE and the status is good.
    let d = unsafe { v.Anonymous.doubleValue };
    d.is_finite().then_some(d.max(0.0))
}
impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: our own query, closed once; this frees its counters too.
        unsafe { PdhCloseQuery(self.0) };
    }
}
