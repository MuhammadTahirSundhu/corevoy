//! The terminal of Linux. The Windows twin is `console_windows.rs`.
use super::{mpsc, Key};
use rustix::termios::{tcgetattr, tcgetwinsize, tcsetattr, OptionalActions, Termios};
use std::io::Read;
use tokio::signal::unix::{signal, SignalKind};

/// Puts the old settings of the terminal back when it is dropped.
pub struct Raw(Termios);
impl Drop for Raw {
    fn drop(&mut self) { let _ = tcsetattr(std::io::stdin(), OptionalActions::Now, &self.0); }
}
pub fn open() -> std::io::Result<(Raw, mpsc::Receiver<Key>)> {
    let old = tcgetattr(std::io::stdin())?;
    let mut new = old.clone();
    new.make_raw();
    let mut resized = signal(SignalKind::window_change())?;
    tcsetattr(std::io::stdin(), OptionalActions::Now, &new)?;
    let raw = Raw(old);
    let (tx, rx) = mpsc::channel(256);
    let tx2 = tx.clone();
    tokio::spawn(async move {
        let mut last = size();
        while resized.recv().await.is_some() {
            let now = size();
            if now == last { continue; }
            last = now;
            if let Some((c, r)) = now { if tx2.send(Key::Size(c, r)).await.is_err() { return; } }
        }
    });
    // This thread waits for keys; it ends with the program or when nobody listens.
    std::thread::spawn(move || read(&tx));
    Ok((raw, rx))
}
pub fn size() -> Option<(u16, u16)> {
    let w = tcgetwinsize(std::io::stdout()).ok()?;
    (w.ws_col > 0 && w.ws_row > 0).then_some((w.ws_col, w.ws_row))
}
fn read(tx: &mpsc::Sender<Key>) {
    let (mut buf, mut rest) = ([0u8; 4096], Vec::new());
    loop {
        match std::io::stdin().lock().read(&mut buf) {
            Ok(n) if n > 0 => rest.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            _ => return,
        }
        let text = whole(&mut rest);
        if !text.is_empty() && tx.blocking_send(Key::Text(text)).is_err() { return; }
    }
}
/// Takes all complete signs out; the first bytes of one that is not complete yet stay.
fn whole(b: &mut Vec<u8>) -> String {
    let keep = match std::str::from_utf8(b) { Err(e) if e.error_len().is_none() => b.len() - e.valid_up_to(), _ => 0 };
    let done: Vec<u8> = b.drain(..b.len() - keep).collect();
    String::from_utf8_lossy(&done).into_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn signs_that_come_in_two_parts() {
        let mut b = "aé".as_bytes()[..2].to_vec();
        assert_eq!(super::whole(&mut b), "a");
        b.push("é".as_bytes()[1]);
        assert_eq!(super::whole(&mut b), "é");
        assert!(b.is_empty());
    }
}
