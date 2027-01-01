//! The versions and requirements of crates, as Cargo reads them.
//!
//! Both are parsed with the `semver` crate, the one Cargo itself uses, so
//! that a requirement accepts exactly the versions it accepts for Cargo.
//! They differ from npm's in a few ways that matter for a lockfile: a
//! version keeps its build metadata (`300.5.0+3.5.0`), since crates.io
//! serves it in its URLs and Cargo writes it in `Cargo.lock`, and a bare
//! version (`1.2`) is a caret requirement (`^1.2`).

use std::collections::BTreeSet;

use rkyv::Archive;
use zpm_utils::{DataType, FromFileString, QueryString, QueryStringValue, ToFileString, ToHumanString, impl_file_string_from_str, impl_file_string_serialization};

#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum CargoError {
    #[error("Invalid Cargo version: {0} ({1})")]
    InvalidVersion(String, String),

    #[error("Invalid Cargo version requirement: {0} ({1})")]
    InvalidRequirement(String, String),

    #[error("Invalid Cargo feature: {0}")]
    InvalidFeature(String),

    #[error("Invalid Cargo range parameter: {0}")]
    InvalidRangeParameter(String),

    #[error("Invalid Cargo range parameters: {0}")]
    InvalidRangeParameters(String),

    #[error("Invalid git repository for a crate: {0} ({1})")]
    InvalidGitSource(String, String),
}

/// The version of a crate. It's stored as text, which is what both the
/// lockfile and the archived install state need; `parse` gives the
/// structured version back. The versions are ordered as semver orders them.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct CargoVersion {
    raw: String,
}

impl PartialOrd for CargoVersion {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CargoVersion {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.parse().cmp(&other.parse())
    }
}

impl CargoVersion {
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    pub fn parse(&self) -> semver::Version {
        // The text was checked when the version was created, or by the
        // install that wrote the install state it comes from
        semver::Version::parse(&self.raw)
            .expect("A Cargo version must be valid")
    }

    pub fn is_prerelease(&self) -> bool {
        !self.parse().pre.is_empty()
    }

    /// The same version, as npm's semver understands it, for what reads the
    /// version of any package (constraints, `yarn info`, ...). The build
    /// metadata is left out, and the numbers are capped to those that npm
    /// supports: some crates have a timestamp in their version, and unlike
    /// for PyPI (whose versions don't all have a semver equivalent anyway)
    /// they're better shown capped than not at all.
    pub fn to_lossy_semver(&self) -> zpm_semver::Version {
        let version
            = self.parse();

        let to_component
            = |n: u64| n.min(zpm_semver::MAX_SAFE_INTEGER);

        let rc = match version.pre.is_empty() {
            true => None,
            false => Some(version.pre.as_str().split('.').map(zpm_semver::VersionRc::from_segment).collect::<Vec<_>>().into()),
        };

        zpm_semver::Version::new_from_components(to_component(version.major), to_component(version.minor), to_component(version.patch), rc)
    }

    pub fn satisfies(&self, requirement: &CargoRequirement) -> bool {
        requirement.matches(self)
    }

    /// The versions Cargo considers compatible with each other, and of
    /// which it locks at most one per crate: those of the same major for
    /// `1.0.0` and above, of the same minor for `0.x`, and only the same
    /// patch for `0.0.x`. Prereleases go with their release.
    pub fn compatibility_line(&self) -> String {
        let version
            = self.parse();

        match (version.major, version.minor) {
            (0, 0) => format!("0.0.{}", version.patch),
            (0, minor) => format!("0.{}", minor),
            (major, _) => major.to_string(),
        }
    }
}

impl From<semver::Version> for CargoVersion {
    fn from(version: semver::Version) -> Self {
        Self {
            raw: version.to_string(),
        }
    }
}

impl FromFileString for CargoVersion {
    type Error = CargoError;

    fn from_file_string(src: &str) -> Result<Self, Self::Error> {
        let version
            = semver::Version::parse(src.trim())
                .map_err(|err| CargoError::InvalidVersion(src.to_string(), err.to_string()))?;

        Ok(version.into())
    }
}

impl ToFileString for CargoVersion {
    fn to_file_string(&self) -> String {
        self.raw.clone()
    }
}

impl ToHumanString for CargoVersion {
    fn to_print_string(&self) -> String {
        DataType::Reference.colorize(&self.raw)
    }
}

impl_file_string_from_str!(CargoVersion);
impl_file_string_serialization!(CargoVersion);

/// The versions a dependency on a crate accepts (`1.2`, `~1.2.3`,
/// `>=1, <3`, `*`, ...). It's stored in the form the `semver` crate prints
/// it, so that the same requirement always gives the same descriptor
/// (`1.2` and `^1.2` both become `^1.2`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct CargoRequirement {
    raw: String,
}

impl CargoRequirement {
    pub fn any() -> Self {
        Self {
            raw: semver::VersionReq::STAR.to_string(),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }

    pub fn parse(&self) -> semver::VersionReq {
        // The text was checked when the requirement was created, or by the
        // install that wrote the install state it comes from
        semver::VersionReq::parse(&self.raw)
            .expect("A Cargo requirement must be valid")
    }

    pub fn is_any(&self) -> bool {
        self.parse().comparators.is_empty()
    }

    pub fn intersect(&self, other: &CargoRequirement) -> Self {
        let mut comparators
            = self.parse().comparators;

        for comparator in other.parse().comparators {
            if !comparators.contains(&comparator) {
                comparators.push(comparator);
            }
        }

        semver::VersionReq {comparators}.into()
    }

    /// Whether the requirement accepts the version. As for Cargo, a
    /// prerelease is only accepted by a requirement naming a prerelease of
    /// the same version (`^1.2.0-beta.1` accepts `1.2.0-beta.2`, but not
    /// `1.3.0-beta.1`), and the build metadata is ignored.
    pub fn matches(&self, version: &CargoVersion) -> bool {
        self.parse().matches(&version.parse())
    }
}

impl Default for CargoRequirement {
    fn default() -> Self {
        Self::any()
    }
}

impl From<semver::VersionReq> for CargoRequirement {
    fn from(requirement: semver::VersionReq) -> Self {
        Self {
            raw: requirement.to_string(),
        }
    }
}

impl FromFileString for CargoRequirement {
    type Error = CargoError;

    fn from_file_string(src: &str) -> Result<Self, Self::Error> {
        let src
            = src.trim();

        // A dependency declared without a version accepts them all
        if src.is_empty() {
            return Ok(Self::any());
        }

        let requirement
            = semver::VersionReq::parse(src)
                .map_err(|err| CargoError::InvalidRequirement(src.to_string(), err.to_string()))?;

        Ok(requirement.into())
    }
}

impl ToFileString for CargoRequirement {
    fn to_file_string(&self) -> String {
        self.raw.clone()
    }
}

impl ToHumanString for CargoRequirement {
    fn to_print_string(&self) -> String {
        DataType::Range.colorize(&self.raw)
    }
}

impl_file_string_from_str!(CargoRequirement);
impl_file_string_serialization!(CargoRequirement);

/// What a dependency on a crate asks of it besides a version: the features
/// to enable, and whether to enable its default ones.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct CargoRangeParameters {
    /// Sorted and without duplicates, so that the order the manifest lists
    /// them in doesn't change the descriptor. A feature may also be one of
    /// a dependency of the crate (`serde/std`, or `serde?/std` to leave
    /// that dependency optional).
    features: Vec<String>,

    default_features: bool,
}

impl CargoRangeParameters {
    /// The parameters of a dependency; None if it only asks for the default
    /// features of the crate, which is how the ranges say it, so that
    /// there's only one way to.
    pub fn new<I, S>(features: I, default_features: bool) -> Result<Option<Self>, CargoError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut unique
            = BTreeSet::new();

        for feature in features {
            let feature
                = feature.as_ref().trim();

            if !is_valid_feature(feature) {
                return Err(CargoError::InvalidFeature(feature.to_string()));
            }

            unique.insert(feature.to_string());
        }

        let parameters = Self {
            features: unique.into_iter().collect(),
            default_features,
        };

        Ok((!parameters.is_default()).then_some(parameters))
    }

    pub fn features(&self) -> impl Iterator<Item = &str> {
        self.features.iter().map(|feature| feature.as_str())
    }

    pub fn default_features(&self) -> bool {
        self.default_features
    }

    /// Whether the dependency asks for nothing else than the crate with
    /// its default features, which its range then doesn't need to say.
    pub fn is_default(&self) -> bool {
        self.features.is_empty() && self.default_features
    }
}

impl Default for CargoRangeParameters {
    fn default() -> Self {
        Self {
            features: Vec::new(),
            default_features: true,
        }
    }
}

/// The names Cargo accepts for features (letters, digits, `_`, `-`, `+`
/// and `.`), optionally prefixed by the name of a dependency (`dep/feat`
/// or `dep?/feat`). The separators of our own format (`,`, `&`, `=`, `#`)
/// can't appear in any of them.
fn is_valid_feature(feature: &str) -> bool {
    let is_valid_name = |name: &str| {
        !name.is_empty() && name.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '+' | '.'))
    };

    match feature.split_once('/') {
        Some((dependency, feature)) => {
            is_valid_name(dependency.strip_suffix('?').unwrap_or(dependency)) && is_valid_name(feature)
        },

        None => {
            is_valid_name(feature)
        },
    }
}

impl FromFileString for CargoRangeParameters {
    type Error = CargoError;

    fn from_file_string(src: &str) -> Result<Self, Self::Error> {
        let query_string
            = QueryString::from_file_string(src)
                .map_err(|err| CargoError::InvalidRangeParameters(err.to_string()))?;

        let mut features
            = Vec::new();
        let mut default_features
            = true;

        // Each key can only be given once (the last one wins otherwise)
        for (key, value) in query_string.fields {
            match (key.as_str(), value) {
                ("features", QueryStringValue::String(value)) => {
                    features = value.split(',').map(|feature| feature.to_string()).collect();
                },

                ("default-features", QueryStringValue::String(value)) if value == "false" => {
                    default_features = false;
                },

                _ => {
                    return Err(CargoError::InvalidRangeParameter(key));
                },
            }
        }

        // The parameters that say nothing are left out of the ranges
        Self::new(features, default_features)?
            .ok_or_else(|| CargoError::InvalidRangeParameters(src.to_string()))
    }
}

impl ToFileString for CargoRangeParameters {
    fn to_file_string(&self) -> String {
        let mut parameters
            = Vec::new();

        if !self.features.is_empty() {
            // None of the characters of a feature needs escaping
            parameters.push(format!("features={}", self.features.join(",")));
        }

        if !self.default_features {
            parameters.push("default-features=false".to_string());
        }

        parameters.join("&")
    }
}

impl ToHumanString for CargoRangeParameters {
    fn to_print_string(&self) -> String {
        DataType::Range.colorize(&self.to_file_string())
    }
}

impl_file_string_from_str!(CargoRangeParameters);
impl_file_string_serialization!(CargoRangeParameters);

/// What a dependency wants from a git repository, as the keys of the same
/// name of a `Cargo.toml` say it. Cargo doesn't guess which kind a name is of,
/// and packages got through different ones are different packages to it, even
/// when they lead to the same commit.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash))]
pub enum CargoGitSelector {
    DefaultBranch,
    Branch(String),
    Tag(String),
    Rev(String),
}

impl CargoGitSelector {
    /// The key and the value that a `Cargo.toml` has for it.
    pub fn as_field(&self) -> Option<(&'static str, &str)> {
        match self {
            CargoGitSelector::DefaultBranch => None,
            CargoGitSelector::Branch(branch) => Some(("branch", branch)),
            CargoGitSelector::Tag(tag) => Some(("tag", tag)),
            CargoGitSelector::Rev(rev) => Some(("rev", rev)),
        }
    }

    fn from_field(key: &str, value: String) -> Option<Self> {
        match key {
            "branch" => Some(CargoGitSelector::Branch(value)),
            "tag" => Some(CargoGitSelector::Tag(value)),
            "rev" => Some(CargoGitSelector::Rev(value)),
            _ => None,
        }
    }
}

/// The git repository a crate is from: a *source*, in the words of Cargo. It's
/// written the way `Cargo.lock` does (`git+<url>?branch=<name>`), which has to
/// be reproduced character for character; unlike for the git packages of npm,
/// the URL is thus kept as it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct CargoGitSource {
    url: String,
    selector: CargoGitSelector,
}

impl CargoGitSource {
    pub fn new(url: &str, selector: CargoGitSelector) -> Result<Self, CargoError> {
        let invalid
            = |reason: &str| CargoError::InvalidGitSource(url.to_string(), reason.to_string());

        // The form Cargo gives to the URLs, which it refuses the scp-like
        // addresses for as well
        let parsed_url
            = url::Url::parse(url)
                .map_err(|err| invalid(&err.to_string()))?;

        // Both would be mistaken for what we add to the URL
        if parsed_url.query().is_some() || parsed_url.fragment().is_some() {
            return Err(invalid("the URL can't have a query or a fragment"));
        }

        if let Some((_, "")) = selector.as_field() {
            return Err(invalid("the branch, tag, or revision is empty"));
        }

        Ok(Self {
            url: parsed_url.to_string(),
            selector,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn selector(&self) -> &CargoGitSelector {
        &self.selector
    }

    /// The URL without what Cargo ignores when it compares repositories.
    pub fn canonical_url(&self) -> String {
        let url
            = self.url.trim_end_matches('/');

        // The names of the repositories of GitHub aren't case-sensitive
        let url = match url::Url::parse(url).ok().and_then(|url| url.host_str().map(|host| host == "github.com")) {
            Some(true) => url.to_lowercase(),
            _ => url.to_string(),
        };

        url.strip_suffix(".git").unwrap_or(&url).to_string()
    }

    /// The source as text, with its selector being encoded or not: the older
    /// versions of `Cargo.lock`, and the configuration of Cargo, have it as
    /// it is.
    pub fn format(&self, is_encoded: bool) -> String {
        match self.selector.as_field() {
            Some((key, value)) if is_encoded => format!("git+{}?{}={}", self.url, key, encode_form(value)),
            Some((key, value)) => format!("git+{}?{}={}", self.url, key, value),
            None => format!("git+{}", self.url),
        }
    }
}

/// Encodes a value as HTML forms do, which is what Cargo uses.
fn encode_form(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

impl FromFileString for CargoGitSource {
    type Error = CargoError;

    fn from_file_string(src: &str) -> Result<Self, Self::Error> {
        let invalid
            = |reason: &str| CargoError::InvalidGitSource(src.to_string(), reason.to_string());

        let source = src.strip_prefix("git+")
            .ok_or_else(|| invalid("it must start with `git+`"))?;

        let Some((url, query)) = source.split_once('?') else {
            return Self::new(source, CargoGitSelector::DefaultBranch);
        };

        let mut fields
            = url::form_urlencoded::parse(query.as_bytes());

        let selector = match (fields.next(), fields.next()) {
            (Some((key, value)), None) => CargoGitSelector::from_field(&key, value.into_owned()),
            _ => None,
        };

        let selector
            = selector.ok_or_else(|| invalid("it can only be followed by one of `branch`, `tag`, and `rev`"))?;

        Self::new(url, selector)
    }
}

impl ToFileString for CargoGitSource {
    fn to_file_string(&self) -> String {
        self.format(true)
    }
}

impl ToHumanString for CargoGitSource {
    fn to_print_string(&self) -> String {
        DataType::Range.colorize(&self.to_file_string())
    }
}

impl_file_string_from_str!(CargoGitSource);
impl_file_string_serialization!(CargoGitSource);

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case("git+https://github.com/user/repo.git", CargoGitSelector::DefaultBranch)]
    #[case("git+https://github.com/user/repo?branch=feat%2Fa+b", CargoGitSelector::Branch("feat/a b".to_string()))]
    #[case("git+https://github.com/user/repo?tag=v1.0.0", CargoGitSelector::Tag("v1.0.0".to_string()))]
    #[case("git+ssh://git@example.org/user/repo.git?rev=abcdef", CargoGitSelector::Rev("abcdef".to_string()))]
    #[case("git+file:///srv/repo", CargoGitSelector::DefaultBranch)]
    fn test_git_source(#[case] src: &str, #[case] selector: CargoGitSelector) {
        let source
            = CargoGitSource::from_file_string(src).unwrap();

        assert_eq!(source.selector(), &selector);
        assert_eq!(source.to_file_string(), src);
    }

    #[rstest]
    #[case("https://github.com/user/repo")]
    #[case("git+git@github.com:user/repo.git")]
    #[case("git+https://github.com/user/repo?branch=a&tag=b")]
    #[case("git+https://github.com/user/repo?branch=")]
    #[case("git+https://github.com/user/repo?foo=a")]
    #[case("git+https://github.com/user/repo#main")]
    fn test_invalid_git_source(#[case] src: &str) {
        assert!(CargoGitSource::from_file_string(src).is_err());
    }

    #[rstest]
    #[case("https://github.com/User/Repo.git", "https://github.com/user/repo")]
    #[case("https://github.com/user/repo/", "https://github.com/user/repo")]
    #[case("https://example.org/User/Repo", "https://example.org/User/Repo")]
    fn test_canonical_git_url(#[case] url: &str, #[case] expected: &str) {
        assert_eq!(CargoGitSource::new(url, CargoGitSelector::DefaultBranch).unwrap().canonical_url(), expected);
    }

    #[rstest]
    #[case("1.2.3", "1.2.3")]
    #[case(" 1.2.3 ", "1.2.3")]
    #[case("300.5.0+3.5.0", "300.5.0+3.5.0")]
    #[case("1.0.0-alpha.1+build.5", "1.0.0-alpha.1+build.5")]
    fn test_version(#[case] src: &str, #[case] expected: &str) {
        let version
            = CargoVersion::from_file_string(src).unwrap();

        assert_eq!(version.to_file_string(), expected);
        assert_eq!(CargoVersion::from_file_string(&version.to_file_string()).unwrap(), version);
    }

    #[rstest]
    #[case("1.2")]
    #[case("01.2.3")]
    #[case("v1.2.3")]
    #[case("")]
    fn test_invalid_version(#[case] src: &str) {
        assert!(CargoVersion::from_file_string(src).is_err());
    }

    #[rstest]
    #[case("1.2.3", "1.2.3")]
    #[case("300.5.0+3.5.0", "300.5.0")]
    #[case("1.0.0-alpha.1+build", "1.0.0-alpha.1")]
    #[case("0.1.20261222101530123", "0.1.9007199254740991")]
    fn test_lossy_semver(#[case] version: &str, #[case] expected: &str) {
        assert_eq!(CargoVersion::from_file_string(version).unwrap().to_lossy_semver().to_file_string(), expected);
    }

    #[rstest]
    #[case("1.2.3", "1")]
    #[case("1.0.0-beta.1", "1")]
    #[case("0.3.7", "0.3")]
    #[case("0.0.3", "0.0.3")]
    #[case("0.0.0", "0.0.0")]
    #[case("300.5.0+3.5.0", "300")]
    fn test_compatibility_line(#[case] version: &str, #[case] expected: &str) {
        assert_eq!(CargoVersion::from_file_string(version).unwrap().compatibility_line(), expected);
    }

    #[rstest]
    #[case("1.2", "^1.2")]
    #[case("^1.2", "^1.2")]
    #[case("=1.2.3", "=1.2.3")]
    #[case("~1.2", "~1.2")]
    #[case(">= 1.0, < 2", ">=1.0, <2")]
    #[case("1.*", "1.*")]
    #[case("*", "*")]
    #[case("", "*")]
    fn test_requirement(#[case] src: &str, #[case] expected: &str) {
        let requirement
            = CargoRequirement::from_file_string(src).unwrap();

        assert_eq!(requirement.to_file_string(), expected);
        assert_eq!(CargoRequirement::from_file_string(&requirement.to_file_string()).unwrap(), requirement);
    }

    #[rstest]
    #[case("^1.x.y")]
    #[case("1.2.3 || 2.0.0")]
    #[case(">=1 <2")]
    fn test_invalid_requirement(#[case] src: &str) {
        assert!(CargoRequirement::from_file_string(src).is_err());
    }

    #[rstest]
    // Bare versions are caret requirements
    #[case("1.2", "1.9.0", true)]
    #[case("1.2", "2.0.0", false)]
    #[case("0.3", "0.3.9", true)]
    #[case("0.3", "0.4.0", false)]
    #[case("0.0.3", "0.0.4", false)]
    #[case("~1.2.3", "1.2.9", true)]
    #[case("~1.2.3", "1.3.0", false)]
    #[case("*", "0.0.1", true)]
    // Prereleases only match requirements naming one of the same version
    #[case("*", "1.0.0-alpha", false)]
    #[case("^1.0.0", "1.1.0-alpha", false)]
    #[case("^1.2.0-beta.1", "1.2.0-beta.2", true)]
    #[case("^1.2.0-beta.1", "1.2.0", true)]
    #[case("^1.2.0-beta.1", "1.3.0-beta.1", false)]
    // Build metadata is ignored
    #[case("=300.5.0", "300.5.0+3.5.0", true)]
    #[case("^300", "300.5.0+3.5.0", true)]
    fn test_requirement_matches(#[case] requirement: &str, #[case] version: &str, #[case] expected: bool) {
        let requirement
            = CargoRequirement::from_file_string(requirement).unwrap();
        let version
            = CargoVersion::from_file_string(version).unwrap();

        assert_eq!(requirement.matches(&version), expected);
    }

    #[test]
    fn test_version_order() {
        let mut versions = ["10.0.0", "9.0.0", "1.0.0-beta.2", "1.0.0-beta.10", "1.0.0"]
            .map(|version| CargoVersion::from_file_string(version).unwrap());

        versions.sort();

        assert_eq!(versions.map(|version| version.to_file_string()), ["1.0.0-beta.2", "1.0.0-beta.10", "1.0.0", "9.0.0", "10.0.0"]);
    }

    #[rstest]
    #[case("features=std,derive", "features=derive,std")]
    #[case("features=std,std", "features=std")]
    #[case("default-features=false", "default-features=false")]
    #[case("features=serde?/std,alloc&default-features=false", "features=alloc,serde?/std&default-features=false")]
    #[case("features=serde/std", "features=serde/std")]
    fn test_range_parameters(#[case] src: &str, #[case] expected: &str) {
        let parameters
            = CargoRangeParameters::from_file_string(src).unwrap();

        assert_eq!(parameters.to_file_string(), expected);
        assert_eq!(CargoRangeParameters::from_file_string(&parameters.to_file_string()).unwrap(), parameters);
    }

    #[rstest]
    #[case("features=")]
    #[case("features=a%3Db")]
    #[case("features=dep:serde")]
    #[case("default-features=true")]
    #[case("optional")]
    fn test_invalid_range_parameters(#[case] src: &str) {
        assert!(CargoRangeParameters::from_file_string(src).is_err());
    }
}
