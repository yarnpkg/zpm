//! The requirements of crates as sets of versions the solver can combine.
//!
//! Such a set accepts exactly the versions the requirement does for Cargo,
//! prereleases included: they're only accepted by the requirements naming a
//! prerelease of the same version, which no interval of the usual order of
//! the versions can express (`^1.2` takes `1.3.0`, but not `1.3.0-beta`
//! that comes before it).

use std::{cmp::Ordering, fmt};

use pubgrub::Ranges;
use semver::{BuildMetadata, Comparator, Op, Prerelease, Version, VersionReq};
use zpm_primitives::{CargoRequirement, CargoVersion};

/// A version of a crate, in the order the solver sees them: the
/// prereleases first, then the releases, each in the order of their
/// versions. Requirements are made of intervals of both.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CrateVersion(pub Version);

impl Ord for CrateVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        let is_release
            = |version: &Version| version.pre.is_empty();

        is_release(&self.0).cmp(&is_release(&other.0))
            .then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for CrateVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for CrateVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl From<&CargoVersion> for CrateVersion {
    fn from(version: &CargoVersion) -> Self {
        CrateVersion(version.parse())
    }
}

/// The major, minor and patch numbers of a version.
type Triple = (u64, u64, u64);

fn release((major, minor, patch): Triple) -> CrateVersion {
    CrateVersion(Version::new(major, minor, patch))
}

/// The first of the versions that aren't compatible with the given one
/// anymore (cf `CargoVersion::compatibility_line`).
fn next_line((major, minor, patch): Triple) -> Triple {
    match (major, minor) {
        (0, 0) => (0, 0, patch.saturating_add(1)),
        (0, minor) => (0, minor.saturating_add(1), 0),
        (major, _) => (major.saturating_add(1), 0, 0),
    }
}

pub struct RequirementSet {
    pub versions: Ranges<CrateVersion>,

    /// The only compatibility line the versions can be from, unless the
    /// requirement accepts several (`*`, `>=1`, `>=0.3, <0.5`, ...).
    pub line: Option<String>,
}

impl RequirementSet {
    pub fn new(requirement: &CargoRequirement) -> Self {
        let requirement
            = requirement.parse();

        let (releases, mut line)
            = release_set(&requirement);

        let mut versions
            = releases;

        for comparator in requirement.comparators.iter().filter(|comparator| !comparator.pre.is_empty()) {
            let triple
                = comparator_triple(comparator);

            let prereleases
                = prerelease_set(&requirement, triple);

            if prereleases.is_empty() {
                continue;
            }

            let prerelease_line
                = compatibility_line(triple);

            line = match versions.is_empty() || line.as_ref() == Some(&prerelease_line) {
                true => Some(prerelease_line),
                false => None,
            };

            versions = versions.union(&prereleases);
        }

        RequirementSet {versions, line}
    }
}

fn compatibility_line(triple: Triple) -> String {
    CargoVersion::from(release(triple).0).compatibility_line()
}

fn comparator_triple(comparator: &Comparator) -> Triple {
    (comparator.major, comparator.minor.unwrap_or(0), comparator.patch.unwrap_or(0))
}

/// The releases a requirement accepts, and the compatibility line they're
/// all from, if there's only one.
fn release_set(requirement: &VersionReq) -> (Ranges<CrateVersion>, Option<String>) {
    let mut lower
        = (0, 0, 0);
    let mut upper: Option<Triple>
        = None;

    // Both bounds only have releases, among which the first one of `1.2.3`
    // is `1.2.3` itself; those with build metadata come right after
    for comparator in &requirement.comparators {
        let (comparator_lower, comparator_upper)
            = release_bounds(comparator);

        lower = lower.max(comparator_lower);

        upper = match (upper, comparator_upper) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }

    match upper {
        Some(upper) if upper <= lower => {
            (Ranges::empty(), None)
        },

        Some(upper) => {
            let line = (upper <= next_line(lower))
                .then(|| compatibility_line(lower));

            (Ranges::between(release(lower), release(upper)), line)
        },

        None => {
            (Ranges::higher_than(release(lower)), None)
        },
    }
}

/// The releases a comparator accepts: from the first one, to the second one
/// excluded.
fn release_bounds(comparator: &Comparator) -> (Triple, Option<Triple>) {
    let start
        = comparator_triple(comparator);

    // The first version that doesn't start like the comparator
    let (major, minor, patch)
        = (comparator.major, comparator.minor, comparator.patch);

    let end = match (minor, patch) {
        (None, _) => (major.saturating_add(1), 0, 0),
        (Some(minor), None) => (major, minor.saturating_add(1), 0),
        (Some(minor), Some(patch)) => (major, minor, patch.saturating_add(1)),
    };

    match comparator.op {
        Op::Exact | Op::Wildcard if comparator.pre.is_empty() => (start, Some(end)),

        // Only the prerelease itself
        Op::Exact | Op::Wildcard => (start, Some(start)),

        // What follows a prerelease starts with its release
        Op::Greater if comparator.pre.is_empty() => (end, None),
        Op::Greater | Op::GreaterEq => (start, None),

        Op::Less => ((0, 0, 0), Some(start)),
        Op::LessEq if comparator.pre.is_empty() => ((0, 0, 0), Some(end)),
        Op::LessEq => ((0, 0, 0), Some(start)),

        Op::Tilde => match minor {
            None => (start, Some(end)),
            Some(minor) => (start, Some((major, minor.saturating_add(1), 0))),
        },

        Op::Caret => match (major, minor, patch) {
            (0, None, _) | (0, Some(0), None) => (start, Some(end)),
            _ => (start, Some(next_line(start))),
        },

        // Cargo can't get an operator this build doesn't know: it uses the
        // same crate to parse them
        _ => (start, Some(start)),
    }
}

/// The prereleases of a version that a requirement accepts, provided that
/// it names one of them.
fn prerelease_set(requirement: &VersionReq, triple: Triple) -> Ranges<CrateVersion> {
    let prerelease = |pre: &Prerelease| CrateVersion(Version {
        major: triple.0,
        minor: triple.1,
        patch: triple.2,
        pre: pre.clone(),
        build: BuildMetadata::EMPTY,
    });

    // `0` is the lowest prerelease there is
    let lowest
        = Prerelease::new("0").unwrap();

    // The set holds the prereleases of this version only; the first one of
    // the next version comes right after them
    let next_version = CrateVersion(Version {
        major: triple.0,
        minor: triple.1,
        patch: triple.2.saturating_add(1),
        pre: lowest.clone(),
        build: BuildMetadata::EMPTY,
    });

    let mut set
        = Ranges::between(prerelease(&lowest), next_version);

    for comparator in &requirement.comparators {
        let is_same_version
            = comparator.minor.is_some() && comparator.patch.is_some() && comparator_triple(comparator) == triple;

        if !is_same_version || comparator.pre.is_empty() {
            // All the prereleases of the version compare the same way; the
            // other comparator is there for them to be considered at all
            let anchor = Comparator {
                op: Op::GreaterEq,
                major: triple.0,
                minor: Some(triple.1),
                patch: Some(triple.2),
                pre: lowest.clone(),
            };

            let anchored = VersionReq {
                comparators: vec![comparator.clone(), anchor],
            };

            if !anchored.matches(&prerelease(&lowest).0) {
                return Ranges::empty();
            }

            continue;
        }

        let version
            = prerelease(&comparator.pre);

        // The versions only differing by their build metadata are equal to
        // each other, but not for the order; none comes between them and
        // the prerelease with a `0` added
        let after = Prerelease::new(&format!("{}.0", comparator.pre))
            .map(|pre| prerelease(&pre))
            .expect("Assertion failed: A prerelease should accept another identifier");

        set = set.intersection(&match comparator.op {
            Op::Exact | Op::Wildcard => Ranges::between(version, after),
            Op::Greater => Ranges::higher_than(after),
            Op::Less => Ranges::strictly_lower_than(version),
            Op::LessEq => Ranges::strictly_lower_than(after),
            _ => Ranges::higher_than(version),
        });
    }

    set
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use zpm_utils::FromFileString;

    use super::*;

    fn requirement_set(requirement: &str) -> RequirementSet {
        RequirementSet::new(&CargoRequirement::from_file_string(requirement).unwrap())
    }

    /// Every combination of a few numbers, prereleases and build metadata.
    fn all_versions() -> Vec<Version> {
        let mut versions
            = Vec::new();

        for major in 0..4 {
            for minor in 0..4 {
                for patch in 0..4 {
                    for suffix in ["", "+5.1.0", "-0", "-alpha", "-alpha.0", "-alpha.1", "-alpha.1+7", "-beta", "-beta.2"] {
                        versions.push(Version::parse(&format!("{major}.{minor}.{patch}{suffix}")).unwrap());
                    }
                }
            }
        }

        versions
    }

    #[test]
    fn it_should_accept_the_same_versions_as_cargo() {
        let versions
            = all_versions();

        let mut comparators
            = Vec::new();

        for op in ["=", ">", ">=", "<", "<=", "~", "^", ""] {
            for version in ["0", "1", "0.0", "0.1", "1.2", "0.0.0", "0.0.2", "0.1.2", "1.2.0", "1.2.3", "0.0.2-alpha", "0.1.2-alpha.1", "1.2.3-beta", "2.0.0-0", "1.0.0-alpha"] {
                comparators.push(format!("{op}{version}"));
            }
        }

        comparators.extend(["*", "1.*", "0.*", "0.0.*", "1.2.*"].map(str::to_string));

        let pairs = comparators.iter().step_by(3)
            .flat_map(|a| comparators.iter().step_by(2).map(move |b| format!("{a}, {b}")))
            .filter(|pair| !pair.contains("*"))
            .collect::<Vec<_>>();

        for source in comparators.iter().chain(&pairs) {
            let requirement
                = VersionReq::parse(source).unwrap();

            let set
                = requirement_set(source);

            let mut lines
                = std::collections::BTreeSet::new();

            for version in &versions {
                let is_accepted
                    = requirement.matches(version);

                assert_eq!(set.versions.contains(&CrateVersion(version.clone())), is_accepted, "{source} and {version}");

                if is_accepted {
                    lines.insert(CargoVersion::from(version.clone()).compatibility_line());
                }
            }

            if let Some(line) = &set.line {
                assert!(lines.iter().all(|accepted_line| accepted_line == line), "{source} accepts {lines:?}, not only {line}");
            }
        }
    }

    #[rstest]
    #[case("1.2", Some("1"))]
    #[case("=1.2.3", Some("1"))]
    #[case("~1", Some("1"))]
    #[case(">=1.2, <2", Some("1"))]
    #[case(">=1.2, <1.5", Some("1"))]
    #[case("1.0.0-alpha", Some("1"))]
    #[case("=1.0.0-alpha", Some("1"))]
    #[case("0.3", Some("0.3"))]
    #[case("0.0.5", Some("0.0.5"))]
    #[case("0", None)]
    #[case("0.0", None)]
    #[case("*", None)]
    #[case(">=1", None)]
    #[case(">=0.3, <0.5", None)]
    #[case("<2", None)]
    #[case(">2, <1", None)]
    fn it_should_tell_when_the_versions_are_all_compatible(#[case] requirement: &str, #[case] line: Option<&str>) {
        assert_eq!(requirement_set(requirement).line.as_deref(), line);
    }
}
