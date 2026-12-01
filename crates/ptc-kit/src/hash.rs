//! Line splitting and 3-hex UTF-16 FNV-1a line hashing.

/// Compute the 3-hex UTF-16 FNV-1a line hash.
pub fn line_hash(text: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for unit in text.encode_utf16() {
        h ^= u32::from(unit);
        h = h.wrapping_mul(0x0100_0193);
    }
    let folded = (h ^ (h >> 12) ^ (h >> 24)) & 0x0fff;
    format!("{folded:03x}")
}

/// Format a 1-based `line#hash` reference.
pub fn line_ref(line_number: usize, text: &str) -> String {
    format!("{line_number}#{}", line_hash(text))
}

/// Split UTF-8 file text into normalized lines.
///
/// Strips one trailing `\n` before splitting and strips trailing `\r` from each line.
pub fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let trimmed = text.strip_suffix('\n').unwrap_or(text);
    trimmed
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// Lookup 1-based line text safely (returns empty string if out of range).
pub fn get_line<'a>(lines: &'a [&'a str], line_number: usize) -> &'a str {
    line_number
        .checked_sub(1)
        .and_then(|idx| lines.get(idx).copied())
        .unwrap_or("")
}
