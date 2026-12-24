/// Joins token bytes into text. A token can end halfway through a character,
/// which is common for Chinese and emoji, so the rest is held for the next one.
#[derive(Default)]
pub struct Utf8Stream(Vec<u8>);

impl Utf8Stream {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.0.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.0) {
                Ok(s) => {
                    out.push_str(s);
                    self.0.clear();
                    return out;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    out.push_str(&String::from_utf8_lossy(&self.0[..valid]));
                    // `None` means the character is unfinished, not wrong.
                    let Some(bad) = e.error_len() else {
                        self.0.drain(..valid);
                        return out;
                    };
                    out.push(char::REPLACEMENT_CHARACTER);
                    self.0.drain(..valid + bad);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_back_half_a_character() {
        let mut s = Utf8Stream::default();
        let bytes = "a好".as_bytes();
        assert_eq!(s.push(&bytes[..2]), "a");
        assert_eq!(s.push(&bytes[2..]), "好");
    }

    #[test]
    fn replaces_bytes_that_can_never_be_text() {
        assert_eq!(Utf8Stream::default().push(b"a\xffb"), "a\u{fffd}b");
    }
}
