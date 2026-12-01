// SPDX-License-Identifier: GPL-3.0-or-later
//! Text read from RGScan's own files.

/// The UTF-8 byte-order mark that some editors (such as Windows Notepad, or PowerShell's
/// `Out-File`) put at the start of a file.
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// The bytes without a UTF-8 byte-order mark at the start, if there is one, so a settings or
/// project file saved by such an editor can still be read (the maintainer's request,
/// 2026-12-02). Only one mark is removed, and only at the start.
pub fn strip_utf8_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_leading_bom_is_removed() {
        assert_eq!(strip_utf8_bom(b"\xEF\xBB\xBF{}"), b"{}");
        assert_eq!(strip_utf8_bom(b"{}"), b"{}");
        assert_eq!(strip_utf8_bom(b""), b"");
        assert_eq!(strip_utf8_bom(b"\xEF\xBB\xBF\xEF\xBB\xBF{}"), b"\xEF\xBB\xBF{}");
        assert_eq!(strip_utf8_bom(b"{\xEF\xBB\xBF}"), b"{\xEF\xBB\xBF}");
    }
}
