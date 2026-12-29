//! Takes dangerous terminal codes out of the output of another PC. With them it could write the clipboard,
//! change the window title, hide text or make the terminal type. Colours stay.

/// Longest colour code that is kept.
const MAX: usize = 64;

#[derive(Default)]
enum At { #[default] Text, Esc, /** ESC with a sign in between, like `ESC ( B`. */ Between, Csi(String), /** Text for the terminal itself (OSC, DCS, APC, PM, SOS). true = OSC, which BEL may end. */ Hidden(bool) }

/// Remembers where it is: a code may be cut anywhere between two pieces. One filter per stream.
#[derive(Default)]
pub struct Filter(At);

impl Filter {
    pub fn clean(&mut self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() { self.sign(c, &mut out); }
        out
    }
    fn sign(&mut self, c: char, out: &mut String) {
        // Starts of a code, everywhere; also the one-sign forms U+0080 to U+009F.
        let start = match c {
            '\u{1b}' => Some(At::Esc),
            '\u{9b}' => Some(At::Csi(String::new())),
            '\u{9d}' => Some(At::Hidden(true)),
            '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => Some(At::Hidden(false)),
            // CAN and SUB break a code off, U+009C ends a hidden text; a line end does both here, so that an open code cannot hide everything after it.
            '\u{18}' | '\u{1a}' | '\u{80}'..='\u{9f}' | '\n' => Some(At::Text),
            _ => None,
        };
        if let Some(at) = start {
            self.0 = at;
            if c == '\n' { out.push(c); }
            return;
        }
        let next = match std::mem::take(&mut self.0) {
            At::Text => {
                if !c.is_control() || matches!(c, '\r' | '\t' | '\u{8}') { out.push(c); }
                At::Text
            }
            At::Esc => match c {
                '[' => At::Csi(String::new()),
                ']' => At::Hidden(true),
                'P' | 'X' | '^' | '_' => At::Hidden(false),
                ' '..='/' => At::Between,
                '0'..='~' => At::Text,
                _ => return self.sign(c, out),
            },
            At::Between => match c { ' '..='/' => At::Between, '0'..='~' => At::Text, _ => return self.sign(c, out) },
            At::Csi(mut p) => match c {
                'm' if p.len() <= MAX && p.bytes().all(|b| b.is_ascii_digit() || b == b';' || b == b':') => {
                    out.push_str("\u{1b}[");
                    out.push_str(&p);
                    out.push('m');
                    At::Text
                }
                '@'..='~' => At::Text,
                ' '..='?' => { if p.len() <= MAX { p.push(c); } At::Csi(p) }
                _ => return self.sign(c, out),
            },
            At::Hidden(osc) => if osc && c == '\u{7}' { At::Text } else { At::Hidden(osc) },
        };
        self.0 = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_colours_stay() {
        for (from, to) in [
            ("a\x1b[1;38;5;8mred\x1b[0m\x1b[m b\r\n\tc", "a\x1b[1;38;5;8mred\x1b[0m\x1b[m b\r\n\tc"),
            ("a\x1b]52;c;ZXZpbA==\x07b", "ab"), ("a\x1b]0;title\x1b\\b", "ab"), ("a\u{9d}52;c;eA==\u{9c}b", "ab"), ("\x1b]8;;http://x\x07link\x1b]8;;\x07", "link"),
            ("a\x1bP+q544e\x1b\\b", "ab"), ("a\x1b_x\x07y\x1b\\b", "ab"), ("a\x1b^x\x1b\\b\x1bXy\x1b\\c", "abc"),
            ("a\x1b[2J\x1b[H\x1b[6n\x1b[?1049h\x1b[?2004h\x1b[1Ab\x1b[>4;1mc\x1b[1 qd", "abcd"), ("a\u{9b}2Jb\u{9b}31mc", "ab\x1b[31mc"),
            ("a\x1bcb\x1b(0c\x1b7d\x07e\u{85}f\0g\x7f", "abcdefg"), ("\x1b]0;x\x1b[31mred", "\x1b[31mred"), ("\x1b[31\x1b]0;t\x07ok", "ok"),
            // An open code hides at most its own line.
            ("\x1b]0;open\nnext\x1b[3\nlast", "\nnext\nlast"), ("\x1b\u{e4}\x1b[\u{e4}", "\u{e4}\u{e4}"),
        ] {
            assert_eq!(Filter::default().clean(from), to, "{from:?}");
            // The same, cut at every place and into single signs.
            for (i, _) in from.char_indices() {
                let mut f = Filter::default();
                assert_eq!(f.clean(&from[..i]) + &f.clean(&from[i..]), to, "{from:?} cut at {i}");
            }
            let mut f = Filter::default();
            assert_eq!(from.chars().map(|c| f.clean(&c.to_string())).collect::<String>(), to);
        }
        let long = format!("\x1b[{}mx", "1;".repeat(9000));
        assert_eq!(Filter::default().clean(&long), "x");
    }
}
