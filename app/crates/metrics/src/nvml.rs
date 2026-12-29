#![allow(unsafe_code)] // NVIDIA's own library, only if the driver put it into System32
use std::ffi::{c_char, c_void};
use windows::{core::{s, HSTRING, PCSTR}, Win32::{Foundation::{FreeLibrary, HMODULE}, System::LibraryLoader::*}};

type Init = unsafe extern "C" fn() -> i32;
type Count = unsafe extern "C" fn(*mut u32) -> i32;
type ByIndex = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type Name = unsafe extern "C" fn(*mut c_void, *mut c_char, u32) -> i32;
type Temp = unsafe extern "C" fn(*mut c_void, i32, *mut u32) -> i32;

pub struct Nvml { lib: Lib, dev: *mut c_void, temp: Temp }
/// Unloads the library, after nvmlShutdown if it was started.
struct Lib { h: HMODULE, end: Option<Init> }
// SAFETY: NVML is documented as thread-safe; its handles belong to the process.
unsafe impl Send for Nvml {}

impl Nvml {
    /// `gpu` = the name from DXGI. With several NVIDIA cards only the one with this name is taken.
    pub fn open(gpu: &str) -> Option<Self> {
        let path = crate::sys::system_dir()?.join("nvml.dll");
        if !path.is_file() { return None; }
        // SAFETY: full path in System32, and what it needs is also searched only there.
        let h = unsafe { LoadLibraryExW(&HSTRING::from(path.as_path()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
        let mut lib = Lib { h, end: None };
        // SAFETY: the types above are the ones of nvml.h (C calls, 0 = success); all pointers are valid.
        unsafe {
            let init: Init = std::mem::transmute(lib.get(s!("nvmlInit_v2"))?);
            let end: Init = std::mem::transmute(lib.get(s!("nvmlShutdown"))?);
            let count: Count = std::mem::transmute(lib.get(s!("nvmlDeviceGetCount_v2"))?);
            let by_index: ByIndex = std::mem::transmute(lib.get(s!("nvmlDeviceGetHandleByIndex_v2"))?);
            let get_name: Name = std::mem::transmute(lib.get(s!("nvmlDeviceGetName"))?);
            let temp: Temp = std::mem::transmute(lib.get(s!("nvmlDeviceGetTemperature"))?);
            if init() != 0 { return None; }
            lib.end = Some(end);
            let mut n = 0;
            if count(&mut n) != 0 { return None; }
            for i in 0..n.min(16) {
                let mut dev = std::ptr::null_mut();
                if by_index(i, &mut dev) != 0 { continue; }
                let mut buf = [0u8; 96];
                let ok = get_name(dev, buf.as_mut_ptr().cast(), buf.len() as u32) == 0;
                let name = String::from_utf8_lossy(buf.split(|b| *b == 0).next().unwrap_or(&[])).into_owned();
                if n == 1 || (ok && name == gpu) { return Some(Self { lib, dev, temp }); }
            }
        }
        None
    }
    pub fn temperature(&self) -> Option<f32> {
        debug_assert!(self.lib.end.is_some());
        let mut t = 0;
        // SAFETY: NVML is loaded and started as long as `self` lives. 0 = the GPU sensor.
        (unsafe { (self.temp)(self.dev, 0, &mut t) } == 0 && (1..150).contains(&t)).then_some(t as f32)
    }
}
impl Lib {
    fn get(&self, name: PCSTR) -> Option<unsafe extern "system" fn() -> isize> {
        // SAFETY: the library is loaded and the name ends with a zero.
        unsafe { GetProcAddress(self.h, name) }
    }
}
impl Drop for Lib {
    fn drop(&mut self) {
        // SAFETY: closed once, after the last call into the library.
        unsafe {
            if let Some(end) = self.end { end(); }
            let _ = FreeLibrary(self.h);
        }
    }
}
