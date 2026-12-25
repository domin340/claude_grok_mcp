//! The API key, in a type that can't be printed, copied or saved by accident.

use zeroize::Zeroizing;

/// Wiped from memory when dropped. It deliberately has no Debug, Display, Clone or Serialize.
pub struct Key(Zeroizing<String>);

/// Any run of the key this long counts as a leak.
const LEAK_LENGTH: usize = 12;
const PREFIX: &str = "xai-";

fn is_key_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

impl Key {
    /// Accepts text shaped like an xAI key.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let valid = text.starts_with(PREFIX)
            && (24..=256).contains(&text.len())
            && text.chars().all(is_key_char);
        valid.then(|| Self(Zeroizing::new(text.to_owned())))
    }

    /// For encryption and the request header only.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Whether the text holds the key or any sizeable part of it.
    pub fn appears_in(&self, text: &str) -> bool {
        self.0.as_bytes()[PREFIX.len()..]
            .windows(LEAK_LENGTH)
            .any(|part| text.as_bytes().windows(LEAK_LENGTH).any(|w| w.eq_ignore_ascii_case(part)))
    }
}

/// Whether the text holds anything shaped like an xAI key, whoever it belongs to.
pub fn looks_like_a_key(text: &str) -> bool {
    text.match_indices(PREFIX)
        .any(|(at, _)| text[at + PREFIX.len()..].chars().take_while(|c| is_key_char(*c)).count() >= 20)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "xai-abcdefghijklmnopqrstuvwxyz0123456789";

    #[test]
    fn accepts_only_key_shaped_text() {
        assert!(Key::parse(&format!("  {KEY}\r\n")).is_some());
        for bad in ["", "xai-short", "sk-abcdefghijklmnopqrstuvwxyz", "xai-abcdefghijklmnop qrstuvwxyz", "xai-ąbcdefghijklmnopqrstuvwxyz"] {
            assert!(Key::parse(bad).is_none());
        }
    }

    #[test]
    fn finds_the_key_whole_or_in_part() {
        let key = Key::parse(KEY).unwrap();
        assert!(key.appears_in(&format!("Bearer {KEY}!")));
        assert!(key.appears_in("…ends in opqrstuvwxyz…"));
        assert!(key.appears_in("OPQRSTUVWXYZ"));
        assert!(!key.appears_in("nothing here, not even abcdefghijk"));
        assert!(!key.appears_in(""));
    }

    #[test]
    fn spots_other_peoples_keys() {
        assert!(looks_like_a_key("my key is xai-AAAAAAAAAAAAAAAAAAAAAAAA lol"));
        assert!(!looks_like_a_key("the xai-org account"));
    }
}
