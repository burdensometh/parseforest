use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CodecError(pub String);

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CodecError {}

pub fn escape_field(text: &str) -> String {
    let mut output = String::new();
    for ch in text.chars() {
        match ch {
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            ch if ch.is_control() => output.push_str(&format!("\\u{{{:x}}}", ch as u32)),
            ch => output.push(ch),
        }
    }
    output
}

pub fn unescape_field(text: &str) -> Result<String, CodecError> {
    let mut output = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => output.push('\\'),
            Some('n') => output.push('\n'),
            Some('r') => output.push('\r'),
            Some('t') => output.push('\t'),
            Some('u') => {
                if chars.next() != Some('{') {
                    return Err(CodecError("unicode escape needs '{'".into()));
                }
                let mut digits = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(value) if value.is_ascii_hexdigit() => digits.push(value),
                        _ => return Err(CodecError("invalid unicode escape".into())),
                    }
                }
                let value = u32::from_str_radix(&digits, 16)
                    .map_err(|_| CodecError("invalid unicode scalar".into()))?;
                output.push(
                    char::from_u32(value)
                        .ok_or_else(|| CodecError("invalid unicode scalar".into()))?,
                );
            }
            Some(other) => return Err(CodecError(format!("unknown escape \\{other}"))),
            None => return Err(CodecError("trailing escape".into())),
        }
    }
    Ok(output)
}

pub fn parse_u64(text: &str) -> Result<u64, CodecError> {
    if let Some(hex) = text.strip_prefix("0x") {
        u64::from_str_radix(hex, 16).map_err(|_| CodecError(format!("invalid integer {text:?}")))
    } else if text
        .chars()
        .any(|ch| ch.is_ascii_hexdigit() && ch.is_ascii_alphabetic())
    {
        u64::from_str_radix(text, 16).map_err(|_| CodecError(format!("invalid integer {text:?}")))
    } else {
        text.parse::<u64>()
            .map_err(|_| CodecError(format!("invalid integer {text:?}")))
    }
}
