//! The terminal of Windows. The Linux twin is `console_linux.rs`.
#![allow(unsafe_code)] // Windows console calls
use super::{mpsc, Key};
use windows::Win32::{Foundation::HANDLE, System::Console::*};

/// Puts the old console modes back when it is dropped.
pub struct Raw { input: (HANDLE, CONSOLE_MODE), output: (HANDLE, CONSOLE_MODE) }
// SAFETY: standard handles belong to the process.
unsafe impl Send for Raw {}
impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: the standard handles are open as long as the program runs.
        unsafe { let _ = SetConsoleMode(self.input.0, self.input.1); let _ = SetConsoleMode(self.output.0, self.output.1); }
    }
}
pub fn open() -> windows::core::Result<(Raw, mpsc::Receiver<Key>)> {
    // SAFETY: standard handles and valid out pointers; checked by the results.
    let raw = unsafe {
        let (i, o) = (GetStdHandle(STD_INPUT_HANDLE)?, GetStdHandle(STD_OUTPUT_HANDLE)?);
        let (mut im, mut om) = Default::default();
        GetConsoleMode(i, &mut im)?;
        GetConsoleMode(o, &mut om)?;
        let raw = Raw { input: (i, im), output: (o, om) };
        SetConsoleMode(i, ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_WINDOW_INPUT | ENABLE_EXTENDED_FLAGS)?;
        SetConsoleMode(o, ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN)?;
        raw
    };
    let (tx, rx) = mpsc::channel(256);
    // This thread waits in Windows for keys; it ends with the program or when nobody listens.
    std::thread::spawn(move || read(&tx));
    Ok((raw, rx))
}
pub fn size() -> Option<(u16, u16)> {
    let mut b = CONSOLE_SCREEN_BUFFER_INFO::default();
    // SAFETY: valid out pointer.
    unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE).ok()?, &mut b) }.ok()?;
    let w = b.srWindow;
    Some((u16::try_from(w.Right - w.Left + 1).ok()?, u16::try_from(w.Bottom - w.Top + 1).ok()?))
}
fn read(tx: &mpsc::Sender<Key>) {
    // SAFETY: standard handle.
    let Ok(h) = (unsafe { GetStdHandle(STD_INPUT_HANDLE) }) else { return };
    let mut last = size();
    // First half of a sign that needs two UTF-16 units.
    let mut half: Option<u16> = None;
    loop {
        let (mut rec, mut n) = ([INPUT_RECORD::default(); 256], 0);
        // SAFETY: the slice carries its length; Windows writes at most so many records.
        if unsafe { ReadConsoleInputW(h, &mut rec, &mut n) }.is_err() { return; }
        let mut units: Vec<u16> = half.take().into_iter().collect();
        let mut resized = false;
        for r in &rec[..n as usize] {
            match u32::from(r.EventType) {
                KEY_EVENT => {
                    // SAFETY: EventType says which part of the union is valid.
                    let k = unsafe { r.Event.KeyEvent };
                    // SAFETY: the W call fills UnicodeChar.
                    let c = unsafe { k.uChar.UnicodeChar };
                    // Signs typed with Alt and numbers, and pasted ones, may come with the release of Alt (0x12).
                    if c != 0 && (k.bKeyDown.as_bool() || k.wVirtualKeyCode == 0x12) { units.extend(std::iter::repeat_n(c, usize::from(k.wRepeatCount.clamp(1, 1000)))); }
                }
                WINDOW_BUFFER_SIZE_EVENT => resized = true,
                _ => {}
            }
        }
        if units.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) { half = units.pop(); }
        if !units.is_empty() && tx.blocking_send(Key::Text(String::from_utf16_lossy(&units))).is_err() { return; }
        if resized {
            let now = size();
            if now != last { last = now; if let Some((c, r)) = now { if tx.blocking_send(Key::Size(c, r)).is_err() { return; } } }
        }
    }
}
