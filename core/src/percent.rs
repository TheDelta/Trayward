//! Percent-encoding (`%20`) undone, for every address the core reads: `file://` paths, a proxy's or
//! a broker's user name and password.

/// `text`'s bytes with its `%xx` escapes undone; a `%` without two hex digits after it stays.
pub(crate) fn decoded(text: &str) -> Vec<u8> {
    let digit = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16)).and_then(|d| u8::try_from(d).ok());
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match (b, digit(bytes.get(i + 1)), digit(bytes.get(i + 2))) {
            (b'%', Some(high), Some(low)) => {
                out.push(high * 16 + low);
                i += 3;
            }
            _ => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undoes_escapes_and_keeps_the_rest() {
        assert_eq!(decoded("my%20box%2Fa"), b"my box/a");
        assert_eq!(decoded("%C3%a4%ff"), b"\xc3\xa4\xff");
        // Not escapes: cut off, no hex digits, a sign.
        for text in ["100%", "%2", "%zz", "%+1", "\u{e4}%\u{e4}"] {
            assert_eq!(decoded(text), text.as_bytes());
        }
    }
}
