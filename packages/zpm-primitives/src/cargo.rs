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
use url::Url;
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

    #[error("Invalid git repository: {0} ({1})")]
    InvalidGitUrl(String, String),

    #[error("Invalid source of a crate: {0}")]
    InvalidSource(String),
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

/// What a crate is taken from in a git repository, as the manifests name
/// it. Cargo tells them apart even when they lead to the same commit.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash))]
pub enum CargoGitRevision {
    // In the order Cargo sorts them in
    Tag(String),
    Branch(String),

    /// A commit, possibly abbreviated, or the name of a reference that is
    /// neither a branch nor a tag (`refs/pull/1/head`).
    Rev(String),

    DefaultBranch,
}

impl CargoGitRevision {
    /// The key Cargo gives to the revision, in the manifests and in its
    /// lockfile, along with its value.
    pub fn key_value(&self) -> Option<(&'static str, &str)> {
        match self {
            CargoGitRevision::Tag(tag) => Some(("tag", tag)),
            CargoGitRevision::Branch(branch) => Some(("branch", branch)),
            CargoGitRevision::Rev(rev) => Some(("rev", rev)),
            CargoGitRevision::DefaultBranch => None,
        }
    }

    pub fn from_key_value(key: &str, value: &str) -> Option<Self> {
        match key {
            "tag" => Some(CargoGitRevision::Tag(value.to_string())),
            "branch" => Some(CargoGitRevision::Branch(value.to_string())),
            "rev" => Some(CargoGitRevision::Rev(value.to_string())),
            _ => None,
        }
    }
}

/// The git repository a crate comes from, rather than crates.io.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Archive, rkyv::Serialize, rkyv::Deserialize)]
#[rkyv(derive(PartialEq, Eq, PartialOrd, Ord, Hash))]
pub struct CargoGitSource {
    url: String,
    revision: CargoGitRevision,
}

impl CargoGitSource {
    pub fn new(url: &str, revision: CargoGitRevision) -> Result<Self, CargoError> {
        let invalid
            = |reason: &str| CargoError::InvalidGitUrl(url.to_string(), reason.to_string());

        let mut parsed_url
            = Url::parse(url)
                .map_err(|err| invalid(&err.to_string()))?;

        if parsed_url.cannot_be_a_base() {
            return Err(invalid("it must be a URL, such as ssh://git@example.org/repository.git"));
        }

        // Cargo ignores it
        parsed_url.set_fragment(None);

        Ok(Self {
            url: parsed_url.to_string(),
            revision,
        })
    }

    /// The URL as it's declared, which is what the repository must be
    /// fetched from.
    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn revision(&self) -> &CargoGitRevision {
        &self.revision
    }

    /// The form that all the ways to write the URL of a same repository
    /// share, following what Cargo does. It's only meant for comparisons: a
    /// server may not know the repository by that URL.
    pub fn canonical(&self) -> CargoGitSource {
        let mut url
            = Url::parse(&self.url)
                .expect("Assertion failed: The URL was checked when the source got created");

        if let Ok(mut segments) = url.path_segments_mut() {
            segments.pop_if_empty();
        }

        if url.host_str() == Some("github.com") {
            let https_url
                = format!("https{}", &url[url::Position::AfterScheme..]);

            url = Url::parse(&https_url)
                .expect("Assertion failed: Changing the scheme of a URL should keep it valid");

            let path
                = url.path().to_lowercase();

            url.set_path(&path);
        }

        if let Some(path) = url.path().strip_suffix(".git").map(|path| path.to_string()) {
            url.set_path(&path);
        }

        CargoGitSource {
            url: url.to_string(),
            revision: self.revision.clone(),
        }
    }
}

/// Escapes what has a meaning in the parameters of our ranges; the URLs are
/// otherwise left readable.
fn encode_parameter(value: &str) -> String {
    let mut encoded
        = String::new();

    for ch in value.chars() {
        match ch {
            '%' | '&' | '#' | '=' | ' ' => encoded.push_str(&format!("%{:02X}", ch as u32)),
            _ => encoded.push(ch),
        }
    }

    encoded
}

/// `git=<url>`, followed by `&branch=<name>`, `&tag=<name>` or `&rev=<name>`.
impl FromFileString for CargoGitSource {
    type Error = CargoError;

    fn from_file_string(src: &str) -> Result<Self, Self::Error> {
        let invalid
            = || CargoError::InvalidSource(src.to_string());

        let query_string
            = QueryString::from_file_string(src)
                .map_err(|_| invalid())?;

        let mut url
            = None;
        let mut revision
            = CargoGitRevision::DefaultBranch;

        for (key, value) in query_string.fields {
            let QueryStringValue::String(value) = value else {
                return Err(invalid());
            };

            if key == "git" {
                url = Some(value);
                continue;
            }

            if revision != CargoGitRevision::DefaultBranch {
                return Err(invalid());
            }

            revision = CargoGitRevision::from_key_value(&key, &value)
                .ok_or_else(invalid)?;
        }

        Self::new(&url.ok_or_else(invalid)?, revision)
    }
}

impl ToFileString for CargoGitSource {
    fn to_file_string(&self) -> String {
        let url
            = format!("git={}", encode_parameter(&self.url));

        match self.revision.key_value() {
            Some((key, value)) => format!("{}&{}={}", url, key, encode_parameter(value)),
            None => url,
        }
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

    #[rstest]
    #[case("git=https://github.com/yarnpkg/zpm.git", "git=https://github.com/yarnpkg/zpm.git")]
    #[case("git=https://example.org/foo&branch=feat/bar", "git=https://example.org/foo&branch=feat/bar")]
    #[case("branch=next&git=https://example.org/foo", "git=https://example.org/foo&branch=next")]
    #[case("git=ssh://git@example.org/foo&tag=a%26b", "git=ssh://git@example.org/foo&tag=a%26b")]
    #[case("git=https://example.org/foo%23bar&rev=abc", "git=https://example.org/foo&rev=abc")]
    fn test_git_source(#[case] src: &str, #[case] expected: &str) {
        let source
            = CargoGitSource::from_file_string(src).unwrap();

        assert_eq!(source.to_file_string(), expected);
        assert_eq!(CargoGitSource::from_file_string(expected).unwrap(), source);
    }

    #[rstest]
    #[case("branch=next")]
    #[case("git=https://example.org/foo&branch=next&tag=v1")]
    #[case("git=https://example.org/foo&commit=abc")]
    #[case("git=git@github.com:yarnpkg/zpm.git")]
    #[case("git=../foo")]
    fn test_invalid_git_source(#[case] src: &str) {
        assert!(CargoGitSource::from_file_string(src).is_err());
    }

    #[rstest]
    #[case("https://github.com/Yarnpkg/ZPM.git", "https://github.com/yarnpkg/zpm")]
    #[case("ssh://git@github.com/yarnpkg/zpm/", "https://git@github.com/yarnpkg/zpm")]
    #[case("https://example.org/Foo.git/", "https://example.org/Foo")]
    #[case("file:///repositories/foo", "file:///repositories/foo")]
    fn test_canonical_git_source(#[case] url: &str, #[case] expected: &str) {
        let source
            = CargoGitSource::new(url, CargoGitRevision::DefaultBranch).unwrap();

        assert_eq!(source.canonical().url(), expected);
    }
}
