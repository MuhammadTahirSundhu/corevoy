//! Facts that the PC's firmware reports (SMBIOS tables).
#[derive(Debug, Default, PartialEq)]
pub struct Bios { pub ram_mts: Option<u32>, pub cpu_max_mhz: Option<u32>, pub laptop: Option<bool> }

pub fn read() -> Bios {
    let raw = crate::sys::smbios();
    // 8 bytes header of Windows, then the tables.
    raw.get(8..).map(parse).unwrap_or_default()
}
fn parse(mut t: &[u8]) -> Bios {
    let mut b = Bios::default();
    while t.len() >= 4 {
        let (kind, len) = (t[0], t[1] as usize);
        if kind == 127 || len < 4 || len > t.len() { break; }
        let s = &t[..len];
        let word = |at: usize| s.get(at..at + 2).map(|w| u32::from(u16::from_le_bytes([w[0], w[1]]))).filter(|v| *v != 0 && *v != 0xFFFF);
        match kind {
            // Chassis: portable, laptop, notebook, sub notebook, tablet, convertible, detachable. 1, 2 = not said.
            3 => b.laptop = b.laptop.or(match s.get(5).map(|c| c & 0x7F) { None | Some(0..=2) => None, Some(c) => Some(matches!(c, 8..=10 | 14 | 30..=32)) }),
            4 => b.cpu_max_mhz = b.cpu_max_mhz.max(word(0x14).filter(|m| (500..=6500).contains(m))),
            // Memory module: the speed it runs at, else its own speed. Mixed modules run at the slowest.
            17 if word(0x0C).is_some() => if let Some(v) = word(0x20).or(word(0x15)) { b.ram_mts = Some(b.ram_mts.map_or(v, |o| o.min(v))) },
            _ => {}
        }
        // The texts after the table end with two zeros.
        let Some(end) = t[len..].windows(2).position(|w| w == [0, 0]) else { break };
        t = &t[len + end + 2..];
    }
    b
}
#[cfg(test)]
#[allow(clippy::unwrap_used)] // a failing test may panic
mod tests {
    use super::*;
    fn table(kind: u8, len: usize, set: &[(usize, u16)]) -> Vec<u8> {
        let mut t = vec![0; len];
        (t[0], t[1]) = (kind, len as u8);
        for (at, v) in set { t[*at..at + 2].copy_from_slice(&v.to_le_bytes()); }
        t.extend(b"text\0\0");
        t
    }
    #[test]
    fn reads_memory_and_chassis() {
        let raw = [table(3, 9, &[(5, 10)]), table(17, 40, &[(0x0C, 8192), (0x15, 5600), (0x20, 4800)]), table(17, 40, &[(0x15, 1000)]), table(4, 48, &[(0x14, 4700)])].concat();
        assert_eq!(parse(&raw), Bios { ram_mts: Some(4800), cpu_max_mhz: Some(4700), laptop: Some(true) });
    }
    #[test]
    fn broken_tables_do_no_harm() {
        for raw in [&[][..], &[17, 200, 0, 0], &[17, 0, 0, 0, 0], &[17, 4, 0, 0, 1]] { assert_eq!(parse(raw), Bios::default()); }
    }
}
