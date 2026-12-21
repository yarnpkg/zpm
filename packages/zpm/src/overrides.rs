//! Rules replacing or removing the dependencies of packages, whatever the
//! file they were written in.
//!
//! The `resolutions` field of the manifests is one way to write them (cf
//! `manifest::resolutions`, which lowers its entries into the rules of this
//! module); it only exposes part of what a rule can express. The install
//! doesn't know where a rule comes from: it only applies `OverrideSet`s.
//!
//! A rule is made of a matcher, which selects the dependencies it applies
//! to, and of an action. Rules are ordered: the first one matching a
//! dependency is the one that applies to it.

use std::collections::BTreeMap;

use zpm_primitives::{AnonymousSemverRange, AnonymousTagRange, Descriptor, Ident, Range, RegistrySemverRange, RegistryTagRange};
use zpm_semver::pubgrub::ToRanges;
use zpm_utils::ToFileString;

/// Which packages the dependency must be declared by.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ParentFilter {
    /// Any package.
    Any,

    /// Any version of a package.
    Ident(Ident),

    /// The versions of a package within a range.
    Versions {
        ident: Ident,
        range: zpm_semver::Range,
    },
}

impl ParentFilter {
    pub fn matches(&self, parent: &Ident, parent_version: &zpm_semver::Version) -> bool {
        match self {
            ParentFilter::Any
                => true,

            ParentFilter::Ident(ident)
                => ident == parent,

            ParentFilter::Versions {ident, range}
                => ident == parent && range.check(parent_version),
        }
    }
}

/// What the dependency must ask for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RequirementFilter {
    /// Anything.
    Any,

    /// This very range, as written by the package declaring the dependency
    /// (cf `canonical_requirement` for what is ignored when comparing; the
    /// range doesn't have to be canonical itself).
    Exact(Range),

    /// Any semver range this version satisfies. That's how a rule can
    /// replace a package by a patched copy of one of its versions: the
    /// dependencies the copy can't stand for are left alone.
    SatisfiedBy(zpm_semver::Version),

    /// Any semver range accepting at least one of the versions this range
    /// accepts.
    Intersects(zpm_semver::Range),
}

impl RequirementFilter {
    /// Matches the dependencies asking for this very range. Filters built
    /// from equivalent ranges (`npm:^1.0.0` and `^1.0.0`) are the same one.
    pub fn exact(range: &Range) -> Self {
        RequirementFilter::Exact(canonical_requirement(range))
    }

    pub fn matches(&self, range: &Range) -> bool {
        match self {
            RequirementFilter::Any
                => true,

            RequirementFilter::Exact(expected)
                => canonical_requirement(expected) == canonical_requirement(range),

            RequirementFilter::SatisfiedBy(version) => match canonical_requirement(range) {
                Range::AnonymousSemver(params) => params.range.check(version),
                _ => false,
            },

            RequirementFilter::Intersects(expected) => match canonical_requirement(range) {
                Range::AnonymousSemver(params) => ranges_intersect(expected, &params.range),
                _ => false,
            },
        }
    }
}

/// Whether some version satisfies both ranges.
///
/// When one of them is a single version, it's checked against the other one
/// rather than compared as an interval: only `check` knows that prereleases
/// only satisfy the ranges mentioning a prerelease of the same version
/// (`^1.0.0` and `*` can't resolve to `1.5.0-beta.1`, although it sits
/// between their bounds). That's also how `semver.intersects` behaves.
fn ranges_intersect(a: &zpm_semver::Range, b: &zpm_semver::Range) -> bool {
    if let Some(version) = a.exact_version() {
        return b.check(&version);
    }

    if let Some(version) = b.exact_version() {
        return a.check(&version);
    }

    !a.to_ranges().intersection(&b.to_ranges()).is_empty()
}

/// Selects the dependencies a rule applies to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OverrideMatcher {
    /// The name the dependency is declared under.
    pub target: Ident,
    pub parent: ParentFilter,
    pub requirement: RequirementFilter,
}

impl OverrideMatcher {
    /// Matches every dependency on the given package.
    pub fn new(target: Ident) -> Self {
        Self {
            target,
            parent: ParentFilter::Any,
            requirement: RequirementFilter::Any,
        }
    }

    pub fn with_parent(mut self, parent: ParentFilter) -> Self {
        self.parent = parent;
        self
    }

    pub fn with_requirement(mut self, requirement: RequirementFilter) -> Self {
        self.requirement = requirement;
        self
    }

    pub fn matches(&self, parent: &Ident, parent_version: &zpm_semver::Version, dependency: &Descriptor) -> bool {
        self.target == dependency.ident
            && self.parent.matches(parent, parent_version)
            && self.requirement.matches(&dependency.range)
    }

    /// A string identifying the matcher, for the hashes that must change
    /// when the rules do. The matchers the `resolutions` field can express
    /// are rendered the way they're written there (`parent@range/target`,
    /// `target@range`, ...); the string isn't meant to be parsed back.
    pub fn fingerprint(&self) -> String {
        let mut fingerprint
            = String::new();

        match &self.parent {
            ParentFilter::Any => {},

            ParentFilter::Ident(ident) => {
                fingerprint.push_str(&ident.to_file_string());
                fingerprint.push('/');
            },

            ParentFilter::Versions {ident, range} => {
                fingerprint.push_str(&ident.to_file_string());
                fingerprint.push('@');
                fingerprint.push_str(&range.to_file_string());
                fingerprint.push('/');
            },
        }

        fingerprint.push_str(&self.target.to_file_string());

        match &self.requirement {
            RequirementFilter::Any => {},

            RequirementFilter::Exact(range) => {
                fingerprint.push('@');
                fingerprint.push_str(&canonical_requirement(range).to_file_string());
            },

            RequirementFilter::SatisfiedBy(version) => {
                fingerprint.push_str("@satisfied-by:");
                fingerprint.push_str(&version.to_file_string());
            },

            RequirementFilter::Intersects(range) => {
                fingerprint.push_str("@intersects:");
                fingerprint.push_str(&range.to_file_string());
            },
        }

        fingerprint
    }
}

/// What happens to the dependencies a rule matches.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OverrideAction {
    /// The dependency asks for this range instead.
    Replace(Range),

    /// The dependency is dropped.
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OverrideRule {
    pub matcher: OverrideMatcher,
    pub action: OverrideAction,
}

/// An ordered list of rules.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverrideSet {
    rules: Vec<OverrideRule>,

    /// The positions of the rules targeting each package, in order.
    by_target: BTreeMap<Ident, Vec<usize>>,
}

impl OverrideSet {
    pub fn new(rules: impl IntoIterator<Item = OverrideRule>) -> Self {
        let mut set
            = Self::default();

        for rule in rules {
            set.by_target.entry(rule.matcher.target.clone())
                .or_default()
                .push(set.rules.len());

            set.rules.push(rule);
        }

        set
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &OverrideRule> {
        self.rules.iter()
    }

    /// Whether any rule targets dependencies on the given package.
    pub fn has_rules_for(&self, target: &Ident) -> bool {
        self.by_target.contains_key(target)
    }

    /// The rule that applies to a dependency of the given package, if any.
    pub fn find(&self, parent: &Ident, parent_version: &zpm_semver::Version, dependency: &Descriptor) -> Option<&OverrideRule> {
        self.by_target.get(&dependency.ident)?.iter()
            .map(|&index| &self.rules[index])
            .find(|rule| rule.matcher.matches(parent, parent_version, dependency))
    }
}

impl FromIterator<OverrideRule> for OverrideSet {
    fn from_iter<T: IntoIterator<Item = OverrideRule>>(rules: T) -> Self {
        Self::new(rules)
    }
}

/// The range of a dependency, as rules compare it.
///
/// Yarn 4 wrote the rules of the `resolutions` field with an explicit
/// `npm:` protocol (`yarn patch-commit -s` added it to every key it
/// generated), but there it's redundant: `pkg@npm:1.0.0` means the same
/// thing as `pkg@1.0.0`. We drop it from both the rules and the
/// dependencies they're compared against, so that both spellings match.
pub fn canonical_requirement(range: &Range) -> Range {
    match range {
        Range::RegistrySemver(RegistrySemverRange {ident: None, range})
            => Range::AnonymousSemver(AnonymousSemverRange {range: range.clone()}),

        Range::RegistryTag(RegistryTagRange {ident: None, tag})
            => Range::AnonymousTag(AnonymousTagRange {tag: tag.clone()}),

        _ => range.clone(),
    }
}

#[cfg(test)]
mod tests {
    use zpm_utils::FromFileString;

    use super::*;

    fn ident(name: &str) -> Ident {
        Ident::from_file_string(name).unwrap()
    }

    fn range(range: &str) -> Range {
        Range::from_file_string(range).unwrap()
    }

    fn version(version: &str) -> zpm_semver::Version {
        zpm_semver::Version::from_file_string(version).unwrap()
    }

    fn dependency(descriptor: &str) -> Descriptor {
        Descriptor::from_file_string(descriptor).unwrap()
    }

    fn replace(matcher: OverrideMatcher, replacement: &str) -> OverrideRule {
        OverrideRule {
            matcher,
            action: OverrideAction::Replace(range(replacement)),
        }
    }

    #[test]
    fn it_should_apply_the_first_matching_rule() {
        let rules = OverrideSet::new([
            replace(OverrideMatcher::new(ident("child")).with_parent(ParentFilter::Ident(ident("parent"))), "1.0.0"),
            OverrideRule {
                matcher: OverrideMatcher::new(ident("child")).with_requirement(RequirementFilter::Exact(range("^2.0.0"))),
                action: OverrideAction::Remove,
            },
            replace(OverrideMatcher::new(ident("child")), "3.0.0"),
        ]);

        let find = |parent: &str, descriptor: &str| {
            rules.find(&ident(parent), &version("1.0.0"), &dependency(descriptor))
                .map(|rule| rule.action.clone())
        };

        assert_eq!(find("parent", "child@^2.0.0"), Some(OverrideAction::Replace(range("1.0.0"))));
        assert_eq!(find("other", "child@^2.0.0"), Some(OverrideAction::Remove));
        assert_eq!(find("other", "child@npm:^2.0.0"), Some(OverrideAction::Remove));
        assert_eq!(find("other", "child@^4.0.0"), Some(OverrideAction::Replace(range("3.0.0"))));
        assert_eq!(find("parent", "unrelated@^2.0.0"), None);
    }

    #[test]
    fn it_should_match_exact_ranges_however_they_are_spelled() {
        let spellings = [
            RequirementFilter::Exact(range("^1.0.0")),
            RequirementFilter::Exact(range("npm:^1.0.0")),
            RequirementFilter::exact(&range("^1.0.0")),
            RequirementFilter::exact(&range("npm:^1.0.0")),
        ];

        for requirement in spellings {
            let matcher = OverrideMatcher::new(ident("child"))
                .with_requirement(requirement);

            assert!(matcher.matches(&ident("parent"), &version("1.0.0"), &dependency("child@^1.0.0")), "{matcher:?}");
            assert!(matcher.matches(&ident("parent"), &version("1.0.0"), &dependency("child@npm:^1.0.0")), "{matcher:?}");
            assert!(!matcher.matches(&ident("parent"), &version("1.0.0"), &dependency("child@^2.0.0")), "{matcher:?}");
            assert!(!matcher.matches(&ident("parent"), &version("1.0.0"), &dependency("child@npm:other@^1.0.0")), "{matcher:?}");

            assert_eq!(matcher.fingerprint(), "child@^1.0.0");
        }

        assert_eq!(RequirementFilter::exact(&range("npm:^1.0.0")), RequirementFilter::exact(&range("^1.0.0")));
    }

    #[test]
    fn it_should_restrict_rules_to_the_versions_of_a_parent() {
        let matcher = OverrideMatcher::new(ident("child")).with_parent(ParentFilter::Versions {
            ident: ident("parent"),
            range: zpm_semver::Range::from_file_string("^1.0.0").unwrap(),
        });

        assert!(matcher.matches(&ident("parent"), &version("1.2.0"), &dependency("child@^1.0.0")));
        assert!(!matcher.matches(&ident("parent"), &version("2.0.0"), &dependency("child@^1.0.0")));
        assert!(!matcher.matches(&ident("other"), &version("1.2.0"), &dependency("child@^1.0.0")));
    }

    #[test]
    fn it_should_match_the_ranges_a_version_satisfies() {
        let matcher = OverrideMatcher::new(ident("child"))
            .with_requirement(RequirementFilter::SatisfiedBy(version("1.4.2")));

        let cases: &[(&str, bool)] = &[
            ("child@^1.0.0", true),
            ("child@npm:^1.0.0", true),
            ("child@1.4.2", true),
            ("child@*", true),
            ("child@~1.3.0", false),
            ("child@^2.0.0", false),
            ("child@latest", false),
            ("child@npm:other@^1.0.0", false),
            ("other@^1.0.0", false),
        ];

        for &(descriptor, expected) in cases {
            assert_eq!(matcher.matches(&ident("parent"), &version("1.0.0"), &dependency(descriptor)), expected, "{descriptor}");
        }
    }

    #[test]
    fn it_should_match_the_ranges_intersecting_a_range() {
        let cases: &[(&str, &str, bool)] = &[
            ("1.0.0", "child@^1.0.0", true),
            ("1.0.0", "child@npm:^1.0.0", true),
            ("1.0.0", "child@1.0.0", true),
            ("1.0.0", "child@^2.0.0", false),
            ("^1.0.0", "child@1.x || 3.x", true),
            ("^1.0.0", "child@2.x", false),
            ("^1.0.0", "child@>=1.5.0 <3.0.0", true),
            ("*", "child@latest", false),
            ("*", "child@npm:other@^1.0.0", false),
            ("1.5.0-beta.1", "child@^1.0.0", false),
            ("1.5.0-beta.1", "child@^1.5.0-beta.0", true),
            ("2.0.0-rc.1", "child@*", false),
            ("^1.0.0", "child@1.5.0-beta.1", false),
            ("1.0.1-beta.1", "child@^1.0.0-beta.1", false),
            ("1.0.0-beta.2", "child@^1.0.0-beta.1", true),
        ];

        for &(selector, descriptor, expected) in cases {
            let matcher = OverrideMatcher::new(ident("child"))
                .with_requirement(RequirementFilter::Intersects(zpm_semver::Range::from_file_string(selector).unwrap()));

            assert_eq!(matcher.matches(&ident("parent"), &version("1.0.0"), &dependency(descriptor)), expected, "{selector} vs {descriptor}");
        }
    }

    #[test]
    fn it_should_tell_matchers_apart() {
        let parent = ParentFilter::Versions {
            ident: ident("@scope/parent"),
            range: zpm_semver::Range::from_file_string("^1.0.0").unwrap(),
        };

        let fingerprints = [
            OverrideMatcher::new(ident("child")),
            OverrideMatcher::new(ident("child")).with_requirement(RequirementFilter::Exact(range("^1.0.0"))),
            OverrideMatcher::new(ident("child")).with_requirement(RequirementFilter::SatisfiedBy(version("1.0.0"))),
            OverrideMatcher::new(ident("child")).with_requirement(RequirementFilter::Intersects(zpm_semver::Range::from_file_string("1.0.0").unwrap())),
            OverrideMatcher::new(ident("child")).with_parent(ParentFilter::Ident(ident("@scope/parent"))),
            OverrideMatcher::new(ident("child")).with_parent(parent),
        ].map(|matcher| matcher.fingerprint());

        assert_eq!(fingerprints, [
            "child",
            "child@^1.0.0",
            "child@satisfied-by:1.0.0",
            "child@intersects:1.0.0",
            "@scope/parent/child",
            "@scope/parent@^1.0.0/child",
        ]);
    }
}
