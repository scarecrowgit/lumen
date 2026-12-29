//! Pictures sent with a message. They are files beside the chat; the message names them in
//! lines at its end, so they go wherever its words go: the queue, an edit, a rewind and back.

use std::path::PathBuf;

use crate::paths;

/// At most this many with a message, and this big each.
pub const MOST: usize = 10;
pub const BIG: usize = 5 * 1024 * 1024;

const MARK: &str = "[image: ";

/// Where the pictures of a chat are kept.
pub fn dir(chat: &str) -> PathBuf {
    paths::data().join("images").join(chat)
}

/// What the file is by its first bytes: (media type, ending). Only what a model takes.
pub fn kind(b: &[u8]) -> Option<(&'static str, &'static str)> {
    match b {
        [0x89, b'P', b'N', b'G', ..] => Some(("image/png", "png")),
        [0xff, 0xd8, 0xff, ..] => Some(("image/jpeg", "jpg")),
        [b'G', b'I', b'F', b'8', ..] => Some(("image/gif", "gif")),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some(("image/webp", "webp")),
        _ => None,
    }
}

/// Why a picture cannot be sent.
pub fn refused(b: &[u8]) -> Option<&'static str> {
    if kind(b).is_none() {
        Some("Only PNG, JPEG, GIF and WebP pictures can be sent.")
    } else if b.len() > BIG {
        Some("A picture can be 5 MB at most.")
    } else {
        None
    }
}

/// A name Lumen gave: nothing that leads elsewhere.
fn own(name: &str) -> bool {
    name.split_once('.').is_some_and(|(h, e)| h.len() == 16 && h.bytes().all(|c| c.is_ascii_hexdigit()) && ["png", "jpg", "gif", "webp"].contains(&e))
}

fn named(line: &str) -> Option<&str> {
    line.strip_prefix(MARK)?.strip_suffix(']').filter(|n| own(n))
}

/// A message → its words and the names of its pictures.
pub fn split(text: &str) -> (String, Vec<String>) {
    if !text.contains(MARK) {
        return (text.to_owned(), vec![]);
    }
    let names: Vec<String> = text.lines().filter_map(named).map(str::to_owned).collect();
    let words: Vec<&str> = text.lines().filter(|l| named(l).is_none()).collect();
    (words.join("\n").trim().to_owned(), names)
}

pub fn join(words: &str, names: &[String]) -> String {
    let marks = names.iter().map(|n| format!("{MARK}{n}]"));
    let words = Some(words.trim().to_owned()).filter(|w| !w.is_empty());
    words.into_iter().chain(marks).collect::<Vec<_>>().join("\n")
}

const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, x)| n | (*x as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= c.len() { B64[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

pub fn unbase64(t: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(t.len() / 4 * 3);
    let (mut n, mut bits) = (0u32, 0);
    for c in t.bytes().take_while(|c| *c != b'=') {
        n = n << 6 | B64.iter().position(|x| *x == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_and_its_pictures_part_and_meet_again() {
        let names = vec!["0123456789abcdef.png".to_owned(), "fedcba9876543210.jpg".to_owned()];
        let text = join("look\nhere", &names);
        assert_eq!(split(&text), ("look\nhere".into(), names.clone()));
        assert_eq!(split(&join("", &names)).0, "");
        // Only names Lumen gives: nothing typed can point elsewhere.
        for typed in ["[image: ../../key]", "[image: a.png]", "[image: 0123456789abcdef.sh]"] {
            assert_eq!(split(typed), (typed.into(), vec![]));
        }
    }

    #[test]
    fn base64_and_back() {
        for b in [&b""[..], b"f", b"fo", b"foo", b"foobar", &[0, 255, 128, 7]] {
            assert_eq!(unbase64(&base64(b)).unwrap(), b);
        }
        assert_eq!(base64(b"fo"), "Zm8=");
        assert!(unbase64("!!").is_none());
    }
}
