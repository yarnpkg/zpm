use std::hash::{BuildHasher, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) fn is_js_whitespace(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// Converts a string into a number the same way JavaScript's `Number(value)`
/// does (the original shell relies on it to parse durations, file descriptors,
/// and arithmetic operands).
pub(crate) fn js_number(input: &str) -> f64 {
    let text
        = input.trim_matches(is_js_whitespace);

    if text.is_empty() {
        return 0.0;
    }

    match text {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {},
    }

    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(digits) = text.strip_prefix(prefix) {
            if digits.is_empty() {
                return f64::NAN;
            }

            let mut value = 0.0;
            for c in digits.chars() {
                match c.to_digit(radix) {
                    Some(digit) => value = value * radix as f64 + digit as f64,
                    None => return f64::NAN,
                }
            }

            return value;
        }
    }

    let bytes
        = text.as_bytes();

    let mut index = 0;
    let skip_digits = |index: &mut usize| {
        let start = *index;
        while *index < bytes.len() && bytes[*index].is_ascii_digit() {
            *index += 1;
        }
        *index - start
    };

    if matches!(bytes.first(), Some(b'+' | b'-')) {
        index += 1;
    }

    let integer_digits
        = skip_digits(&mut index);

    let mut fraction_digits = 0;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        fraction_digits = skip_digits(&mut index);
    }

    if integer_digits == 0 && fraction_digits == 0 {
        return f64::NAN;
    }

    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        index += 1;

        if matches!(bytes.get(index), Some(b'+' | b'-')) {
            index += 1;
        }

        if skip_digits(&mut index) == 0 {
            return f64::NAN;
        }
    }

    if index != bytes.len() {
        return f64::NAN;
    }

    text.parse::<f64>().unwrap_or(f64::NAN)
}

/// Parses the integer at the start of a string, the same way JavaScript's
/// `parseInt(value, 10)` does. Returns `None` where it would return `NaN`.
pub(crate) fn js_parse_int(input: &str) -> Option<f64> {
    let text
        = input.trim_start_matches(is_js_whitespace);

    let (is_negative, rest) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };

    let digit_count = rest.bytes()
        .take_while(u8::is_ascii_digit)
        .count();

    if digit_count == 0 {
        return None;
    }

    let value
        = rest[..digit_count].parse::<f64>().unwrap_or(f64::INFINITY);

    Some(if is_negative {-value} else {value})
}

/// Resolves a path relative to a directory, normalizing the `.` and `..`
/// segments without accessing the filesystem.
pub(crate) fn resolve_path(base: &Path, target: &str) -> PathBuf {
    let joined
        = base.join(target);

    let mut result
        = PathBuf::new();

    for component in joined.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                result.push(component.as_os_str());
            },

            Component::CurDir => {
            },

            Component::ParentDir => {
                if !matches!(result.components().next_back(), Some(Component::Normal(_))) {
                    if !result.has_root() {
                        result.push("..");
                    }
                } else {
                    result.pop();
                }
            },

            Component::Normal(name) => {
                result.push(name);
            },
        }
    }

    result
}

/// Formats a filesystem error the way Node.js does (`ENOENT: no such file or
/// directory, open '/path'`), as the original shell reported them.
pub(crate) fn fs_error_message(error: &std::io::Error, syscall: &str, path: &Path) -> String {
    let code = match error.kind() {
        std::io::ErrorKind::NotFound => Some("ENOENT: no such file or directory"),
        std::io::ErrorKind::PermissionDenied => Some("EACCES: permission denied"),
        std::io::ErrorKind::AlreadyExists => Some("EEXIST: file already exists"),
        std::io::ErrorKind::IsADirectory => Some("EISDIR: illegal operation on a directory"),
        std::io::ErrorKind::NotADirectory => Some("ENOTDIR: not a directory"),
        _ => None,
    };

    match code {
        Some(code) => format!("{}, {} '{}'", code, syscall, path.display()),
        None => format!("{}, {} '{}'", error, syscall, path.display()),
    }
}

/// A random number between 0 and 32767, like bash's `$RANDOM`.
pub(crate) fn random_u15() -> u32 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let mut hasher
        = std::collections::hash_map::RandomState::new().build_hasher();

    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));

    if let Ok(elapsed) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        hasher.write_u128(elapsed.as_nanos());
    }

    (hasher.finish() % 32768) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_number_parsing() {
        assert_eq!(js_number(""), 0.0);
        assert_eq!(js_number("  12 "), 12.0);
        assert_eq!(js_number("1.5"), 1.5);
        assert_eq!(js_number(".5"), 0.5);
        assert_eq!(js_number("5."), 5.0);
        assert_eq!(js_number("-3"), -3.0);
        assert_eq!(js_number("1e3"), 1000.0);
        assert_eq!(js_number("0x10"), 16.0);
        assert_eq!(js_number("Infinity"), f64::INFINITY);
        assert!(js_number("abc").is_nan());
        assert!(js_number("1a").is_nan());
        assert!(js_number("inf").is_nan());
        assert!(js_number("-0x10").is_nan());
        assert!(js_number(".").is_nan());
        assert!(js_number("1e").is_nan());
    }

    #[test]
    fn js_parse_int_parsing() {
        assert_eq!(js_parse_int("12"), Some(12.0));
        assert_eq!(js_parse_int("12abc"), Some(12.0));
        assert_eq!(js_parse_int("-1"), Some(-1.0));
        assert_eq!(js_parse_int("abc"), None);
        assert_eq!(js_parse_int("?"), None);
        assert_eq!(js_parse_int(""), None);
    }

    #[cfg(unix)]
    #[test]
    fn path_resolution() {
        assert_eq!(resolve_path(Path::new("/a/b"), "c"), PathBuf::from("/a/b/c"));
        assert_eq!(resolve_path(Path::new("/a/b"), "../c"), PathBuf::from("/a/c"));
        assert_eq!(resolve_path(Path::new("/a/b"), "/c/./d"), PathBuf::from("/c/d"));
        assert_eq!(resolve_path(Path::new("/a"), "../../.."), PathBuf::from("/"));
        assert_eq!(resolve_path(Path::new("/a/b"), "."), PathBuf::from("/a/b"));
    }
}
