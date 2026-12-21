use rstest::rstest;
use zpm_utils::FromFileString;

use crate::{range::{OperatorType, Token, TokenType}, Range, Version};

#[rstest]
#[case("1.2.3", "1.2.3", true)]

#[case("^1.2.3", "1.2.0", false)]
#[case("^1.2.3", "1.2.3", true)]
#[case("^1.2.3", "1.2.10", true)]
#[case("^1.2.3", "1.10.0", true)]
#[case("^1.2.3", "1.10.0-rc", false)]
#[case("^1.2.3", "2.0.0-rc", false)]
#[case("^1.2.3", "2.0.0-0", false)]
#[case("^1.2.3", "2.0.0", false)]
#[case("^1.2.3", "2.0.0-0", false)]
#[case("^1.2.3-rc.1", "1.2.3-rc.15", true)]
#[case("^1.2.3-rc.1", "1.3.0-rc.15", false)]
#[case("^1.2.3-rc.1", "2.0.0-rc.15", false)]

#[case("~1.2.3", "1.2.0", false)]
#[case("~1.2.3", "1.2.3", true)]
#[case("~1.2.3", "1.2.10", true)]
#[case("~1.2.3", "1.2.10-rc", false)]
#[case("~1.2.3", "1.10.0", false)]
#[case("~1.2.3", "2.0.0", false)]
#[case("~2", "2.1.1", true)]
#[case("~2", "3.0.0", false)]
#[case("~2.1", "2.1.9", true)]
#[case("~2.1", "2.2.0", false)]
#[case("^0", "0.5.0", true)]
#[case("^0", "1.0.0", false)]
#[case("^0.0", "0.0.5", true)]
#[case("^0.0", "0.1.0", false)]
#[case("^1.2", "1.9.0", true)]

#[case("1 - 2", "2.12.1", true)]
#[case("1 - 2", "3.0.0", false)]
#[case("1.2.3 - 2.3.4", "2.3.4", true)]
#[case("1.2.3 - 2.3.4", "2.3.5", false)]
#[case("1.2.3 - 2.3", "2.3.9", true)]
#[case("1.2.3 - 2.3", "2.4.0", false)]
#[case("1.2.3 - 2.3", "1.2.2", false)]
#[case("0.0.0-alpha - *", "0.0.0-alpha", true)]
#[case("1.2.3 - *", "9.0.0", true)]
#[case("1.2.3 - *", "1.2.2", false)]

#[case(">1.2.3", "1.2.0", false)]
#[case(">1.2.3", "1.2.3", false)]
#[case(">1.2.3", "1.2.10", true)]
#[case(">1.2.3", "1.10.0", true)]
#[case(">1.2.3", "2.0.0", true)]

#[case("^0.7.0", "0.7.45", true)]
#[case("^0.7.0", "0.8.0", false)]
#[case("^0.7.0", "0.7.3-rc", false)]

#[case("^0.0.3", "0.0.3", true)]
#[case("^0.0.3", "0.0.4", false)]
#[case("^0.0.3", "0.0.4-rc", false)]

#[case(">=1.2.3", "1.2.0", false)]
#[case(">=1.2.3", "1.2.3", true)]
#[case(">=1.2.3", "1.2.10", true)]
#[case(">=1.2.3", "1.10.0", true)]
#[case(">=1.2.3", "2.0.0", true)]

#[case("<1.2.3", "1.2.0", true)]
#[case("<1.2.3", "1.2.3", false)]
#[case("<1.2.3", "1.2.10", false)]
#[case("<1.2.3", "1.10.0", false)]
#[case("<1.2.3", "2.0.0", false)]

#[case("<=1.2.3", "1.2.0", true)]
#[case("<=1.2.3", "1.2.3", true)]
#[case("<=1.2.3", "1.2.10", false)]
#[case("<=1.2.3", "1.10.0", false)]
#[case("<=1.2.3", "2.0.0", false)]

#[case(">=1.2.3 <1.10.3", "1.2.0", false)]
#[case(">=1.2.3 <1.10.3", "1.2.3", true)]
#[case(">=1.2.3 <1.10.3", "1.2.10", true)]
#[case(">=1.2.3 <1.10.3", "1.10.0", true)]
#[case(">=1.2.3 <1.10.3", "1.10.3", false)]

#[case("1.2.3 || 1.2.10", "1.2.0", false)]
#[case("1.2.3 || 1.2.10", "1.2.3", true)]
#[case("1.2.3 || 1.2.10", "1.2.10", true)]
#[case("1.2.3 || 1.2.10", "1.10.0", false)]

#[case("*", "1.2.0", true)]
#[case("x", "1.2.0", true)]
#[case("X", "1.2.0", true)]

#[case("1.*", "1.2.0", true)]
#[case("1.x", "1.2.0", true)]
#[case("1.X", "1.2.0", true)]

#[case("1.2.*", "1.2.0", true)]
#[case("1.2.x", "1.2.0", true)]
#[case("1.2.X", "1.2.0", true)]

// Numeric prerelease segments followed by a space must stay numeric
#[case(">=1.0.0-beta.41 <1.0.0-c", "1.0.0-beta.45", true)]
#[case(">=1.0.0-beta.41 <1.0.0-c", "1.0.0-beta.5", false)]
#[case(">=1.0.0-beta.41 <1.0.0-c || ^1.0.0", "1.0.0-beta.45", true)]
#[case(">=1.0.0-beta.41 <1.0.0-c || ^1.0.0", "1.0.0", true)]
#[case(">=1.0.0-rc.2 <1.0.0", "1.0.0-rc.10", true)]

// Components above u32::MAX (https://github.com/yarnpkg/zpm/issues/319)
#[case("^0.99999999150214.0", "0.99999999150214.5", true)]
#[case("^0.99999999150214.0", "0.99999999150215.0", false)]
#[case("^1.99999999150214.0", "1.99999999204721.0", true)]
#[case("^1.99999999150214.0", "1.99999999150213.0", false)]
#[case("^12.99999999204721.0", "12.99999999204721.0", true)]
#[case("~1.0.20240101123456", "1.0.20240101123457", true)]
#[case("~1.0.20240101123456", "1.0.20240101123455", false)]
#[case("~1.0.20240101123456", "1.1.0", false)]
#[case("1.0.20240101123456", "1.0.20240101123456", true)]
#[case(">=4294967295.0.0", "4294967296.0.0", true)]
#[case("<4294967296.0.0", "4294967295.0.0", true)]
#[case("<4294967296.0.0", "4294967296.0.0", false)]
#[case("4294967296.x", "4294967296.5.0", true)]
#[case("4294967296.x", "4294967297.0.0", false)]
#[case(">=1.0.0-rc.4294967296 <1.0.0", "1.0.0-rc.10000000000", true)]

// Ranges whose upper bound is computed from MAX_SAFE_INTEGER components
#[case("^9007199254740991.0.0", "9007199254740991.9007199254740991.9007199254740991", true)]
#[case("^0.9007199254740991.0", "0.9007199254740991.9007199254740991", true)]
#[case("^0.0.9007199254740991", "0.0.9007199254740991", true)]
#[case("~9007199254740991.9007199254740991.0", "9007199254740991.9007199254740991.9007199254740991", true)]
#[case("9007199254740991", "9007199254740991.1.0", true)]
#[case("9007199254740991.x", "9007199254740991.1.0", true)]
#[case("9007199254740991.9007199254740991.x", "9007199254740991.9007199254740991.1", true)]
#[case("1 - 9007199254740991", "9007199254740991.1.0", true)]
#[case("1 - 9007199254740991.9007199254740991", "9007199254740991.9007199254740991.1", true)]
#[case(">9007199254740991.9007199254740991.9007199254740991-9007199254740991", "9007199254740991.9007199254740991.9007199254740991", true)]

// Empty comparator sets match any version, like `*` (checked against node-semver 7.8.5)
#[case("", "0.0.0", true)]
#[case("", "1.2.3", true)]
#[case("", "1.0.0-rc.1", false)]
#[case(" ", "1.2.3", true)]
#[case("  ", "1.2.3", true)]
#[case("||", "1.2.3", true)]
#[case(" || ", "1.2.3", true)]
#[case("1.2.3 ||", "2.5.0", true)]
#[case("1.2.3 ||", "1.0.0-rc.1", false)]
#[case("1.2.3 || ", "2.5.0", true)]
#[case("|| 1.2.3", "2.5.0", true)]
#[case("1.2.3 || || 2.0.0", "2.5.0", true)]
#[case(">1.2.3 ||", "1.0.0", true)]
fn test_range_check(#[case] range: Range, #[case] version: Version, #[case] expected: bool) {
    assert_eq!(range.check(&version), expected);
}

#[rstest]
#[case("^1.2.3", "1.10.0-rc", true)]
#[case("^1.2.3", "2.0.0-rc", false)]

#[case("~1.2.3", "1.2.10-rc", true)]
#[case("~1.2.3", "1.3.0-rc", false)]
#[case("~1.2.3", "2.0.0-rc", false)]

#[case("^0.7.0", "0.7.3-rc", true)]
#[case("^0.7.0", "0.8.0-rc", false)]

#[case("^0.0.3", "0.0.4-rc", false)]
fn test_range_check_ignore_rc(#[case] range: Range, #[case] version: Version, #[case] expected: bool) {
    assert_eq!(range.check_ignore_rc(version), expected);
}

#[rstest]
#[case("1.2.3", Some(Version { major: 1, minor: 2, patch: 3, rc: None }))]
#[case("1.2.3 || 2.3.4", Some(Version { major: 1, minor: 2, patch: 3, rc: None }))]
#[case("2.3.4 || 1.2.3", Some(Version { major: 1, minor: 2, patch: 3, rc: None }))]
#[case("1.2.3 && 2.3.4", None)]
#[case("1.2.3 2.3.4", None)]
#[case("1.2.3 - 2.3.4", Some(Version { major: 1, minor: 2, patch: 3, rc: None }))]
#[case("1", Some(Version { major: 1, minor: 0, patch: 0, rc: None }))]
#[case("1.2", Some(Version { major: 1, minor: 2, patch: 0, rc: None }))]
#[case("(^1.5 || ^1.2 || ^1.3) && <1.4", Some(Version { major: 1, minor: 2, patch: 0, rc: None }))]
#[case("", Some(Version { major: 0, minor: 0, patch: 0, rc: None }))]
#[case("1.2.3 ||", Some(Version { major: 0, minor: 0, patch: 0, rc: None }))]
fn test_range_min(#[case] range: Range, #[case] expected: Option<Version>) {
    assert_eq!(range.range_min(), expected);
}

// node-semver 7.8.5 rejects all of these, except `&&` and parentheses which
// are zpm extensions; they must be parse errors rather than panics later on
#[rstest]
#[case(">")]
#[case("<")]
#[case(">=")]
#[case("<=")]
#[case("=")]
#[case("^")]
#[case("~")]
#[case("&&")]
#[case("1.2.3 &&")]
#[case("&& 1.2.3")]
#[case("1.2.3 && || 2.0.0")]
#[case("()")]
#[case("( )")]
#[case("(")]
#[case(")")]
#[case("1.2.3)")]
#[case("(1.2.3")]
#[case("1.2.3 - ")]
#[case("- 1.2.3")]
fn test_range_invalid(#[case] range: &str) {
    assert!(Range::from_file_string(range).is_err());
}

#[rstest]
#[case(Range::caret(Version { major: 1, minor: 2, patch: 3, rc: None }), "^1.2.3")]
#[case(Range::tilde(Version { major: 1, minor: 2, patch: 3, rc: None }), "~1.2.3")]
#[case(Range::exact(Version { major: 1, minor: 2, patch: 3, rc: None }), "1.2.3")]
fn test_range_factories(#[case] range: Range, #[case] expected: Range) {
    assert_eq!(range, expected);
}

#[test]
fn test_range_tokenize() {
    assert_eq!(Range::tokenize("1.2.3"), Some(vec![
        Token::Operation(
            OperatorType::Equal,
            Version::from_file_string("1.2.3").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("  1.2.3"), Some(vec![
        Token::Operation(
            OperatorType::Equal,
            Version::from_file_string("1.2.3").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("1.2.3   "), Some(vec![
        Token::Operation(
            OperatorType::Equal,
            Version::from_file_string("1.2.3").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("1.2.3 || 2.3.4"), Some(vec![
        Token::Operation(
            OperatorType::Equal,
            Version::from_file_string("1.2.3").unwrap(),
        ),
        Token::Syntax(TokenType::Or),
        Token::Operation(
            OperatorType::Equal,
            Version::from_file_string("2.3.4").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("1.2.3 && 2.3.4"), Some(vec![
        Token::Operation(
            OperatorType::Equal,
            Version::from_file_string("1.2.3").unwrap(),
        ),
        Token::Syntax(TokenType::And),
        Token::Operation(
            OperatorType::Equal,
            Version::from_file_string("2.3.4").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("1.2.3 2.3.4"), Some(vec![
        Token::Operation(
            OperatorType::Equal,
            Version::from_file_string("1.2.3").unwrap(),
        ),
        Token::Syntax(TokenType::SAnd),
        Token::Operation(
            OperatorType::Equal,
            Version::from_file_string("2.3.4").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("1.2.3 - 2.3.4"), Some(vec![
        Token::Operation(
            OperatorType::GreaterThanOrEqual,
            Version::from_file_string("1.2.3").unwrap(),
        ),
        Token::Syntax(TokenType::SAnd),
        Token::Operation(
            OperatorType::LessThanOrEqual,
            Version::from_file_string("2.3.4").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("1"), Some(vec![
        Token::Operation(
            OperatorType::GreaterThanOrEqual,
            Version::from_file_string("1.0.0").unwrap(),
        ),
        Token::Syntax(TokenType::SAnd),
        Token::Operation(
            OperatorType::LessThan,
            Version::from_file_string("2.0.0").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("1.2"), Some(vec![
        Token::Operation(
            OperatorType::GreaterThanOrEqual,
            Version::from_file_string("1.2.0").unwrap(),
        ),
        Token::Syntax(TokenType::SAnd),
        Token::Operation(
            OperatorType::LessThan,
            Version::from_file_string("1.3.0").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("^1.2.3"), Some(vec![
        Token::Operation(
            OperatorType::GreaterThanOrEqual,
            Version::from_file_string("1.2.3").unwrap(),
        ),
        Token::Syntax(TokenType::SAnd),
        Token::Operation(
            OperatorType::LessThan,
            Version::from_file_string("2.0.0-0").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("~1.2.3"), Some(vec![
        Token::Operation(
            OperatorType::GreaterThanOrEqual,
            Version::from_file_string("1.2.3").unwrap(),
        ),
        Token::Syntax(TokenType::SAnd),
        Token::Operation(
            OperatorType::LessThan,
            Version::from_file_string("1.3.0-0").unwrap(),
        ),
    ].into()));

    assert_eq!(Range::tokenize("(1.2.3)"), Some(vec![
        Token::Syntax(TokenType::LParen),
        Token::Operation(
            OperatorType::Equal,
            Version::from_file_string("1.2.3").unwrap(),
        ),
        Token::Syntax(TokenType::RParen),
    ].into()));
}

#[test]
fn test_range_max_safe_integer() {
    assert!(Range::from_file_string("^1.2.9007199254740991").is_ok());
    assert!(Range::from_file_string("^1.2.9007199254740992").is_err());
    assert!(Range::from_file_string(">=9007199254740992.0.0").is_err());
    assert!(Range::from_file_string("1 - 9007199254740992").is_err());
}

#[rstest]
// Several alternatives on both sides
#[case(&["^16.8.0 || ^17.0.0 || ^18.0.0", "^18.0.0 || ^19.0.0"], Some("^18.0.0"))]
#[case(&["^1.0.0 || ^2.0.0", "^1.5.0 || ^2.3.0"], Some("^1.5.0 || ^2.3.0"))]
#[case(&[">=1.0.0 <1.5.0 || >=2.0.0", "^1.2.0 || ^2.0.0"], Some(">=1.2.0 <1.5.0 || ^2.0.0"))]
#[case(&["^1.0.0 || ^2.0.0 || ^3.0.0", "^2.0.0 || ^3.0.0", ">=2.5.0"], Some("^2.5.0 || ^3.0.0"))]
#[case(&["^1.0.0 || ^2.0.0", ">=1.5.0 <2.3.0"], Some("^1.5.0 || >=2.0.0 <2.3.0"))]
// Alternatives that overlap are merged
#[case(&["^1.0.0 || ^1.2.0", "^1.0.0"], Some("^1.0.0"))]
#[case(&["^1.2.0 || ^2.0.0 || ^1.0.0", "*"], Some("^1.0.0 || ^2.0.0"))]
// Partial overlap
#[case(&[">=1.2.0", "^1.0.0"], Some("^1.2.0"))]
#[case(&["^1.0.0", ">=1.5.0 <3.0.0"], Some("^1.5.0"))]
#[case(&[">=1.0.0 <2.5.0", "^2.0.0"], Some(">=2.0.0 <2.5.0"))]
#[case(&["~1.2.0", "^1.0.0"], Some("~1.2.0"))]
#[case(&["1.x", "^1.2.3"], Some("^1.2.3"))]
#[case(&[">1.0.0", "<2.0.0"], Some(">1.0.0 <2.0.0"))]
#[case(&["<2.0.0", "<=1.5.0"], Some("<=1.5.0"))]
#[case(&[">=18", ">=16"], Some(">=18.0.0"))]
// No overlap
#[case(&["^16.8.0 || ^17.0.0 || ^18.0.0", "^19.0.0"], None)]
#[case(&["<2.0.0", ">=2.0.0"], None)]
#[case(&[">1.0.0", "<=1.0.0"], None)]
#[case(&["^1.0.0", "^2.0.0", "*"], None)]
// Exact versions
#[case(&["1.0.0", "^1.0.0"], Some("1.0.0"))]
#[case(&["1.0.0", "1.1.0"], None)]
#[case(&["1.0.0", "^1.1.0"], None)]
#[case(&["<=2.0.0", ">=2.0.0"], Some("2.0.0"))]
// Prereleases
#[case(&["^1.0.0-rc.1", "^1.0.0"], Some("^1.0.0"))]
#[case(&["^1.0.0-rc.1", ">=1.0.0-rc.3"], Some("^1.0.0-rc.3"))]
#[case(&[">=1.0.0-rc.1 <2.0.0", "^1.0.0"], Some("^1.0.0"))]
#[case(&["1.0.0-rc.1", "^1.0.0-rc.0"], Some("1.0.0-rc.1"))]
#[case(&["2.0.0-rc.1", "^1.0.0"], None)]
// Versions below 1.0.0, whose caret ranges are narrower
#[case(&["^0.2.3", "~0.2.4"], Some("^0.2.4"))]
#[case(&["^0.0.3", ">=0.0.3"], Some("^0.0.3"))]
#[case(&[">=0.2.3 <1.0.0-0", "*"], Some(">=0.2.3 <1.0.0-0"))]
// Nothing to intersect with
#[case(&["*", "^1.0.0"], Some("^1.0.0"))]
#[case(&["*", "*"], Some("*"))]
#[case(&["^1.2.3"], Some("^1.2.3"))]
fn test_range_intersection(#[case] ranges: &[&str], #[case] expected: Option<&str>) {
    let ranges = ranges.iter()
        .map(|range| Range::from_file_string(range).unwrap())
        .collect::<Vec<_>>();

    let intersection
        = Range::intersection(&ranges);

    assert_eq!(intersection.as_ref().map(|range| range.source.as_str()), expected);

    // Whatever its spelling, the result must accept the versions that all
    // the ranges accept, and only those
    let versions = [
        "0.0.3", "0.0.4", "0.2.3", "0.2.4", "0.3.0", "1.0.0-rc.1", "1.0.0-rc.3", "1.0.0", "1.1.0", "1.2.0", "1.2.3", "1.3.0", "1.4.9", "1.5.0",
        "1.9.9", "2.0.0-rc.1", "2.0.0", "2.3.0", "2.4.9", "2.5.0", "3.0.0", "3.1.0", "4.0.0", "16.8.0", "17.0.1", "18.0.0", "18.3.1", "19.0.0", "20.0.0",
    ];

    for version in versions {
        let version
            = Version::from_file_string(version).unwrap();

        let is_accepted_by_all
            = ranges.iter().all(|range| range.check(&version));
        let is_accepted_by_intersection
            = intersection.as_ref().is_some_and(|range| range.check(&version));

        assert_eq!(is_accepted_by_intersection, is_accepted_by_all, "version {:?}", version);
    }
}
