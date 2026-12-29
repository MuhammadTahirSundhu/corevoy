//! Three words from a shared key: both people read them aloud when two PCs pair.
//! Our own list of 2048 simple English words, 11 bits each, 33 bits together.
const LIST: &str = include_str!("words.txt");

/// The same key always gives the same words. The words say nothing about the key itself.
pub fn three_words(shared: &[u8; 32]) -> [String; 3] {
    let h = blake3::derive_key("Corevoy 2026 three words v1", shared);
    let bits = u64::from_le_bytes([h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]]);
    // The list has exactly 2048 lines (tested), so every 11-bit number has a word.
    [0, 11, 22].map(|s| LIST.lines().nth((bits >> s & 2047) as usize).unwrap_or_default().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    #[test]
    fn list_is_good() {
        let w: Vec<&str> = LIST.lines().collect();
        assert_eq!(w.len(), 2048);
        assert_eq!(w.iter().collect::<BTreeSet<_>>().len(), 2048);
        assert!(w.iter().all(|w| (3..=9).contains(&w.len()) && w.bytes().all(|c| c.is_ascii_lowercase())));
    }
    #[test]
    fn same_key_same_words() {
        assert_eq!(three_words(&[7; 32]), three_words(&[7; 32]));
        let all: BTreeSet<_> = (0..200u8).map(|n| three_words(&[n; 32])).collect();
        assert_eq!(all.len(), 200);
        assert!(all.iter().flatten().all(|w| !w.is_empty()));
    }
}
