#![allow(unsafe_code)] // Windows power requests
use ps_core::types::{PsError, Result};
use windows::{core::PWSTR, Win32::{Foundation::{CloseHandle, HANDLE}, System::{Power::*, Threading::*}}};

/// The PC does not go to sleep by itself while this value is alive. The screen may turn off.
/// Shown by `powercfg /requests`. Windows also ends it when our program ends.
pub struct KeepAwake(HANDLE);
// SAFETY: a power request handle belongs to the process, not to a thread.
unsafe impl Send for KeepAwake {}
unsafe impl Sync for KeepAwake {}
impl KeepAwake {
    pub fn new(why: &str) -> Result<Self> {
        let fail = |e: windows::core::Error| PsError::Internal(format!("cannot keep the PC awake: {}", e.message()));
        let mut text: Vec<u16> = why.encode_utf16().chain([0]).collect();
        let ctx = REASON_CONTEXT { Version: 0, Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING, Reason: REASON_CONTEXT_0 { SimpleReasonString: PWSTR(text.as_mut_ptr()) } };
        // SAFETY: `ctx` and `text` live during the call; Windows copies the text.
        let me = Self(unsafe { PowerCreateRequest(&ctx) }.map_err(fail)?);
        // SAFETY: a valid handle that we own.
        unsafe { PowerSetRequest(me.0, PowerRequestSystemRequired) }.map_err(fail)?;
        // Needed on PCs with Modern Standby; others may refuse it.
        // SAFETY: as above.
        let _ = unsafe { PowerSetRequest(me.0, PowerRequestExecutionRequired) };
        Ok(me)
    }
}
impl Drop for KeepAwake {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once. Closing also ends the requests.
        unsafe {
            let _ = PowerClearRequest(self.0, PowerRequestExecutionRequired);
            let _ = PowerClearRequest(self.0, PowerRequestSystemRequired);
            let _ = CloseHandle(self.0);
        }
    }
}
