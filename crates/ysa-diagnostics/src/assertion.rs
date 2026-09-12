//! Shared limits and text formatting for assertion reports.

use std::fmt::Write;

/// Maximum expressions captured by one assertion.
pub const ASSERT_CAPTURE_LIMIT: usize = 64;
/// Maximum aggregate nesting in a failure report.
pub const ASSERT_VALUE_DEPTH: usize = 3;
/// Maximum elements printed from an aggregate.
pub const ASSERT_VALUE_ELEMENTS: usize = 8;
/// Maximum bytes printed from a string value.
pub const ASSERT_STRING_BYTES: usize = 128;
/// Maximum interpreter or compile-time call frames in a report.
pub const ASSERT_TRACE_LIMIT: usize = 32;

/// Appends a bounded, quoted string with byte escapes and visible truncation.
pub fn write_assertion_string(output: &mut String, value: &str) {
    output.push('"');
    for byte in value.bytes().take(ASSERT_STRING_BYTES) {
        if (32..=126).contains(&byte) && byte != b'"' && byte != b'\\' {
            output.push(char::from(byte));
        } else {
            let _ = write!(output, "\\x{byte:02x}");
        }
    }
    if value.len() > ASSERT_STRING_BYTES {
        output.push_str("<truncated>");
    }
    output.push('"');
}
