//! The text of a line that a program wrote.
//!
//! Programs do not all write UTF-8. On Windows, Java writes its own
//! messages (such as "could not find or load the main class") and, before
//! Java 18, everything else too in the code page of Windows, which is Shift
//! JIS on a Japanese system. Read as UTF-8, that text comes out garbled. So
//! a line that is not UTF-8 is read in that code page.

use std::borrow::Cow;

/// `line` as text: UTF-8 when it is that, otherwise the code page of
/// Windows (on Windows), otherwise UTF-8 with what is not replaced.
pub fn decode(line: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(line) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => match system_code_page(line) {
            Some(text) => Cow::Owned(text),
            None => String::from_utf8_lossy(line),
        },
    }
}

#[cfg(windows)]
fn system_code_page(line: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::CP_ACP;
    from_code_page(line, CP_ACP)
}

#[cfg(not(windows))]
fn system_code_page(_: &[u8]) -> Option<String> {
    None
}

/// `line` read in the Windows code page `code_page`.
#[cfg(windows)]
pub(crate) fn from_code_page(line: &[u8], code_page: u32) -> Option<String> {
    use windows_sys::Win32::Globalization::MultiByteToWideChar;
    if line.is_empty() {
        return Some(String::new());
    }
    let size = i32::try_from(line.len()).ok()?;
    let convert = |to: &mut [u16]| {
        // SAFETY: both pointers are valid for the sizes given with them. With
        // no room for the text, only its size is returned.
        let n = unsafe {
            MultiByteToWideChar(
                code_page,
                0,
                line.as_ptr(),
                size,
                to.as_mut_ptr(),
                i32::try_from(to.len()).unwrap_or(i32::MAX),
            )
        };
        usize::try_from(n).ok().filter(|n| *n > 0)
    };
    let mut wide = vec![0; convert(&mut [])?];
    convert(&mut wide)?;
    Some(String::from_utf16_lossy(&wide))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_stays_as_it_is() {
        let line = "エラー: メイン・クラスを検出できませんでした";
        assert!(matches!(decode(line.as_bytes()), Cow::Borrowed(l) if l == line));
        assert_eq!(decode(b""), "");
    }

    /// The first words of the message in the log of yuko's game, as Java
    /// wrote them on a Japanese Windows.
    #[cfg(windows)]
    #[test]
    fn shift_jis_is_read_in_its_code_page() {
        let shift_jis = b"\x83\x47\x83\x89\x81\x5b: \x83\x81\x83\x43\x83\x93";
        assert_eq!(from_code_page(shift_jis, 932).unwrap(), "エラー: メイン");
    }

    #[cfg(not(windows))]
    #[test]
    fn elsewhere_what_is_not_utf8_is_replaced() {
        assert_eq!(decode(b"a\xffb"), "a\u{fffd}b");
    }
}
