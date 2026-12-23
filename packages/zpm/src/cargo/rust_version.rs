//! The versions of Rust the crates support (their `rust-version`).

/// The major, minor and patch numbers of a version of Rust.
pub type RustVersion = (u64, u64, u64);

/// Reads a `rust-version` field; the numbers it doesn't have are zeros.
pub fn parse_rust_version(source: &str) -> Option<RustVersion> {
    // Prereleases support what their release does
    let release
        = source.trim().split('-').next()?;

    let mut numbers = release.split('.')
        .map(|number| number.parse::<u64>().ok());

    let mut next_number
        = || numbers.next().unwrap_or(Some(0));

    Some((next_number()?, next_number()?, next_number()?))
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case("1.70", Some((1, 70, 0)))]
    #[case("1.70.2", Some((1, 70, 2)))]
    #[case("1.70.0-nightly", Some((1, 70, 0)))]
    #[case("stable", None)]
    fn test_parse_rust_version(#[case] source: &str, #[case] expected: Option<RustVersion>) {
        assert_eq!(parse_rust_version(source), expected);
    }
}
