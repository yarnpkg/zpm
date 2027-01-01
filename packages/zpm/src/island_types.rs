use std::{fmt, str::FromStr};

use pubgrub::{Ranges, VersionSet};
use smallvec::SmallVec;
use zpm_primitives::{Ident, Locator, Reference};
use zpm_semver::pubgrub::PubgrubVersion;
use zpm_utils::ToFileString;

use crate::cargo::requirement::CrateVersion;

// ---------------------------------------------------------------------------
// IslandPackage — the pubgrub P type
// ---------------------------------------------------------------------------

/// What the solver picks a single version for: a package name and, for the
/// ecosystems whose packages can be installed in several versions at once,
/// the slot those versions compete for: the crates have one per line of
/// compatible versions. The slot is always empty for the other ecosystems,
/// which leaves one version per name.
#[derive(Clone, Debug, Default, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct IslandSlot(pub String);

#[derive(Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct IslandPackageKey {
    pub ident: Ident,
    pub slot: IslandSlot,
}

impl IslandPackageKey {
    /// The key of a package that only gets one version.
    pub fn new(ident: Ident) -> Self {
        Self {
            ident,
            slot: IslandSlot::default(),
        }
    }
}

impl fmt::Display for IslandPackageKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.ident)?;

        // The messages would otherwise seem to want several versions of
        // the same package
        if !self.slot.0.is_empty() {
            write!(f, " ({})", self.slot.0)?;
        }

        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub enum IslandPackage {
    Root,
    Named(IslandPackageKey),
    ExtraProxy {
        key: IslandPackageKey,
        extra: String,
    },
    ExtraFeature {
        key: IslandPackageKey,
        extra: String,
    },

    /// Which slot a range spanning several of them uses. Its versions are
    /// those standing for the slots (cf `Ecosystem::slot_version`).
    SlotChoice(SlotChoice),

    /// A feature that a range spanning several slots asks for.
    SlotChoiceFeature {
        choice: SlotChoice,
        feature: String,
    },

    /// Something that a single package of the island can have. Its version
    /// is the package having it.
    Exclusive(String),
}

/// The ranges of a package going by the same text use the same slot, which
/// is what lets the lockfile store what a range resolves to.
#[derive(Clone, Debug, Eq, PartialEq, Hash, PartialOrd, Ord)]
pub struct SlotChoice {
    pub ident: Ident,
    pub range: String,
}

impl fmt::Display for IslandPackage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IslandPackage::Root => write!(f, "<root>"),
            IslandPackage::Named(key) => write!(f, "{}", key),
            IslandPackage::ExtraProxy { key, extra } |
            IslandPackage::ExtraFeature { key, extra } => write!(f, "{}[{}]", key, extra),
            IslandPackage::SlotChoice(choice) => write!(f, "{}@{}", choice.ident, choice.range),
            IslandPackage::SlotChoiceFeature { choice, feature } => write!(f, "{}@{}[{}]", choice.ident, choice.range, feature),
            IslandPackage::Exclusive(name) => write!(f, "the only package with {}", name),
        }
    }
}

impl IslandPackage {
    pub fn key(&self) -> Option<&IslandPackageKey> {
        match self {
            IslandPackage::Named(key)
            | IslandPackage::ExtraProxy { key, .. }
            | IslandPackage::ExtraFeature { key, .. } => Some(key),

            IslandPackage::Root
            | IslandPackage::SlotChoice(_)
            | IslandPackage::SlotChoiceFeature { .. }
            | IslandPackage::Exclusive(_) => None,
        }
    }

    pub fn ident(&self) -> Option<&Ident> {
        match self {
            IslandPackage::Named(key)
            | IslandPackage::ExtraProxy { key, .. }
            | IslandPackage::ExtraFeature { key, .. } => Some(&key.ident),

            IslandPackage::SlotChoice(choice)
            | IslandPackage::SlotChoiceFeature { choice, .. } => Some(&choice.ident),

            IslandPackage::Root | IslandPackage::Exclusive(_) => None,
        }
    }

    /// The package this one is a feature of, or the package itself.
    pub fn without_feature(&self) -> IslandPackage {
        match self {
            IslandPackage::ExtraProxy { key, .. }
            | IslandPackage::ExtraFeature { key, .. } => IslandPackage::Named(key.clone()),

            IslandPackage::SlotChoiceFeature { choice, .. } => IslandPackage::SlotChoice(choice.clone()),

            _ => self.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// IslandVersion — the pubgrub V type, wrapping a Locator
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IslandVersion(pub Locator);

impl IslandVersion {
    pub fn into_inner(self) -> Locator {
        self.0
    }

    /// Extract a semver version from the inner locator's reference, if it has
    /// one (Shorthand or Registry references). Returns `None` for non-semver
    /// references.
    pub fn version(&self) -> Option<zpm_semver::Version> {
        match &self.0.reference {
            Reference::Shorthand(params) => Some(params.version.clone()),
            Reference::Registry(params) => Some(params.version.clone()),
            _ => None,
        }
    }

    /// The version of the crates named by their own name, which is the only
    /// way the solver names those it picks a version for. The aliased form
    /// thus designates a package without being one of its versions.
    pub fn crate_version(&self) -> Option<CrateVersion> {
        match &self.0.reference {
            Reference::CargoShorthand(params) => Some(CrateVersion::from(&params.version)),

            // Those of a slot are all from the same commit
            Reference::CargoGit(params) => Some(CrateVersion::from(&params.version)),
            _ => None,
        }
    }

    /// The PEP 440 version of PyPI references without a pinned artifact.
    pub fn pypi_version(&self) -> Option<pep440_rs::Version> {
        match &self.0.reference {
            Reference::PypiShorthand(params) if params.url.is_none()
                => pep440_rs::Version::from_str(params.version.as_str()).ok(),

            Reference::PypiRegistry(params) if params.url.is_none()
                => pep440_rs::Version::from_str(params.version.as_str()).ok(),

            _ => None,
        }
    }
}

impl fmt::Display for IslandVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.to_file_string())
    }
}

// ---------------------------------------------------------------------------
// ExactSet — set algebra for non-semver version sets
//
// Two variants cover all cases:
//   OneOf([])        = ∅        (empty)
//   OneOf([v])       = {v}      (singleton)
//   OneOf([a, b])    = {a, b}   (finite set)
//   NoneOf([])       = *        (full / universe)
//   NoneOf([v])      = ¬{v}     (complement of singleton)
//   NoneOf([a, b])   = ¬{a, b}  (everything except a and b)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExactSet {
    OneOf(SmallVec<[IslandVersion; 1]>),
    NoneOf(SmallVec<[IslandVersion; 1]>),
}

impl ExactSet {
    pub fn complement(&self) -> ExactSet {
        match self {
            ExactSet::OneOf(vs) => ExactSet::NoneOf(vs.clone()),
            ExactSet::NoneOf(vs) => ExactSet::OneOf(vs.clone()),
        }
    }

    pub fn intersection(&self, other: &ExactSet) -> ExactSet {
        match (self, other) {
            // {a, b, ...} ∩ {c, d, ...} = elements in both
            (ExactSet::OneOf(a), ExactSet::OneOf(b)) => {
                let vs: SmallVec<_> = a.iter()
                    .filter(|v| b.contains(v))
                    .cloned()
                    .collect();
                ExactSet::OneOf(vs)
            }

            // {a, b, ...} ∩ ¬{c, d, ...} = elements in a not excluded by b
            (ExactSet::OneOf(vs), ExactSet::NoneOf(excluded))
            | (ExactSet::NoneOf(excluded), ExactSet::OneOf(vs)) => {
                let kept: SmallVec<_> = vs.iter()
                    .filter(|v| !excluded.contains(v))
                    .cloned()
                    .collect();
                ExactSet::OneOf(kept)
            }

            // ¬{a, b, ...} ∩ ¬{c, d, ...} = ¬(a ∪ b ∪ c ∪ d ∪ ...)
            (ExactSet::NoneOf(a), ExactSet::NoneOf(b)) => {
                let mut merged = a.clone();
                for v in b {
                    if !merged.contains(v) {
                        merged.push(v.clone());
                    }
                }
                ExactSet::NoneOf(merged)
            }
        }
    }

    pub fn contains(&self, v: &IslandVersion) -> bool {
        match self {
            ExactSet::OneOf(vs) => vs.contains(v),
            ExactSet::NoneOf(vs) => !vs.contains(v),
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, ExactSet::OneOf(vs) if vs.is_empty())
    }

    pub fn is_full(&self) -> bool {
        matches!(self, ExactSet::NoneOf(vs) if vs.is_empty())
    }
}

impl fmt::Display for ExactSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExactSet::OneOf(vs) if vs.is_empty() => write!(f, "∅"),
            ExactSet::NoneOf(vs) if vs.is_empty() => write!(f, "*"),
            ExactSet::OneOf(vs) | ExactSet::NoneOf(vs) => {
                if matches!(self, ExactSet::NoneOf(_)) {
                    write!(f, "¬")?;
                }
                write!(f, "{{ ")?;
                for (i, v) in vs.iter().enumerate() {
                    if i > 0 { write!(f, ", ")?; }
                    write!(f, "{}", v)?;
                }
                write!(f, " }}")
            }
        }
    }
}

// ---------------------------------------------------------------------------
// IslandVersionSet — the pubgrub VS type
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum IslandVersionSet {
    Semver(Ranges<PubgrubVersion>),
    Pypi(Ranges<pep440_rs::Version>),
    Cargo(Ranges<CrateVersion>),
    Exact(ExactSet),
}

impl IslandVersionSet {
    pub fn from_semver_range(range: &zpm_semver::Range) -> IslandVersionSet {
        use zpm_semver::pubgrub::ToRanges;
        IslandVersionSet::Semver(range.to_ranges())
    }

    pub fn exact_singleton(v: IslandVersion) -> IslandVersionSet {
        IslandVersionSet::Exact(ExactSet::OneOf(SmallVec::from_elem(v, 1)))
    }

    pub fn from_pypi_specifier(specifier: &zpm_primitives::PypiSpecifierSet) -> Option<IslandVersionSet> {
        if specifier.is_any() {
            return Some(IslandVersionSet::Pypi(Ranges::full()));
        }

        let specifiers
            = pep440_rs::VersionSpecifiers::from_str(specifier.as_str()).ok()
                .or_else(|| pep440_rs::VersionSpecifiers::from_str(&format!("=={}", specifier.as_str())).ok())?;

        Some(IslandVersionSet::Pypi(Ranges::from(specifiers)))
    }

    fn is_pypi_empty(&self) -> bool {
        matches!(self, IslandVersionSet::Pypi(r) if r.is_empty())
    }

    fn is_pypi_full(&self) -> bool {
        matches!(self, IslandVersionSet::Pypi(r) if *r == Ranges::full())
    }

    fn is_cargo_empty(&self) -> bool {
        matches!(self, IslandVersionSet::Cargo(r) if r.is_empty())
    }

    fn is_cargo_full(&self) -> bool {
        matches!(self, IslandVersionSet::Cargo(r) if *r == Ranges::full())
    }

    fn is_semver_empty(&self) -> bool {
        matches!(self, IslandVersionSet::Semver(r) if *r == Ranges::empty())
    }

    fn is_semver_full(&self) -> bool {
        matches!(self, IslandVersionSet::Semver(r) if *r == Ranges::full())
    }

    fn is_exact_empty(&self) -> bool {
        matches!(self, IslandVersionSet::Exact(e) if e.is_empty())
    }

    fn is_exact_full(&self) -> bool {
        matches!(self, IslandVersionSet::Exact(e) if e.is_full())
    }

    fn is_logically_empty(&self) -> bool {
        self.is_semver_empty() || self.is_exact_empty() || self.is_pypi_empty() || self.is_cargo_empty()
    }

    fn is_logically_full(&self) -> bool {
        self.is_semver_full() || self.is_exact_full() || self.is_pypi_full() || self.is_cargo_full()
    }
}

impl PartialEq for IslandVersionSet {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (IslandVersionSet::Semver(a), IslandVersionSet::Semver(b)) => a == b,
            (IslandVersionSet::Pypi(a), IslandVersionSet::Pypi(b)) => a == b,
            (IslandVersionSet::Cargo(a), IslandVersionSet::Cargo(b)) => a == b,
            (IslandVersionSet::Exact(a), IslandVersionSet::Exact(b)) => a == b,
            // Cross-variant: only equal if both logically empty or both logically full
            _ => {
                (self.is_logically_empty() && other.is_logically_empty())
                    || (self.is_logically_full() && other.is_logically_full())
            }
        }
    }
}

impl Eq for IslandVersionSet {}

impl fmt::Display for IslandVersionSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IslandVersionSet::Semver(r) => write!(f, "{}", r),
            IslandVersionSet::Pypi(r) => write!(f, "{}", r),
            IslandVersionSet::Cargo(r) => write!(f, "{}", r),
            IslandVersionSet::Exact(e) => write!(f, "{}", e),
        }
    }
}

impl VersionSet for IslandVersionSet {
    type V = IslandVersion;

    fn empty() -> Self {
        IslandVersionSet::Semver(Ranges::empty())
    }

    fn singleton(v: Self::V) -> Self {
        if let Some(version) = v.pypi_version() {
            return IslandVersionSet::Pypi(Ranges::singleton(version));
        }

        if let Some(version) = v.crate_version() {
            return IslandVersionSet::Cargo(Ranges::singleton(version));
        }

        match v.version() {
            Some(version) => {
                IslandVersionSet::Semver(Ranges::singleton(PubgrubVersion::new(version)))
            }
            None => {
                IslandVersionSet::Exact(ExactSet::OneOf(SmallVec::from_elem(v, 1)))
            }
        }
    }

    fn complement(&self) -> Self {
        match self {
            IslandVersionSet::Semver(r) => IslandVersionSet::Semver(r.complement()),
            IslandVersionSet::Pypi(r) => IslandVersionSet::Pypi(r.complement()),
            IslandVersionSet::Cargo(r) => IslandVersionSet::Cargo(r.complement()),
            IslandVersionSet::Exact(e) => IslandVersionSet::Exact(e.complement()),
        }
    }

    fn intersection(&self, other: &Self) -> Self {
        match (self, other) {
            (IslandVersionSet::Semver(a), IslandVersionSet::Semver(b)) => {
                IslandVersionSet::Semver(a.intersection(b))
            }
            (IslandVersionSet::Pypi(a), IslandVersionSet::Pypi(b)) => {
                IslandVersionSet::Pypi(a.intersection(b))
            }
            (IslandVersionSet::Cargo(a), IslandVersionSet::Cargo(b)) => {
                IslandVersionSet::Cargo(a.intersection(b))
            }
            (IslandVersionSet::Exact(a), IslandVersionSet::Exact(b)) => {
                IslandVersionSet::Exact(a.intersection(b))
            }
            // Cross-variant: semver and exact sets never share values (see
            // is_disjoint), so the intersection is empty unless one side is
            // the full set (in which case we return the other side).
            _ => {
                if self.is_logically_empty() || other.is_logically_empty() {
                    IslandVersionSet::empty()
                } else if self.is_logically_full() {
                    other.clone()
                } else if other.is_logically_full() {
                    self.clone()
                } else {
                    IslandVersionSet::empty()
                }
            }
        }
    }

    fn contains(&self, v: &Self::V) -> bool {
        if self.is_logically_full() {
            return true;
        }

        match self {
            IslandVersionSet::Pypi(r) => {
                match v.pypi_version() {
                    Some(version) => r.contains(&version),
                    None => false,
                }
            }
            IslandVersionSet::Cargo(r) => {
                match v.crate_version() {
                    Some(version) => r.contains(&version),
                    None => false,
                }
            }
            IslandVersionSet::Semver(r) => {
                match v.version() {
                    Some(version) => r.contains(&PubgrubVersion::new(version)),
                    None => false,
                }
            }
            IslandVersionSet::Exact(e) => e.contains(v),
        }
    }

    fn full() -> Self {
        IslandVersionSet::Semver(Ranges::full())
    }

    fn is_disjoint(&self, other: &Self) -> bool {
        match (self, other) {
            (IslandVersionSet::Semver(a), IslandVersionSet::Semver(b)) => a.is_disjoint(b),
            (IslandVersionSet::Pypi(a), IslandVersionSet::Pypi(b)) => a.is_disjoint(b),
            (IslandVersionSet::Cargo(a), IslandVersionSet::Cargo(b)) => a.is_disjoint(b),
            (IslandVersionSet::Exact(a), IslandVersionSet::Exact(b)) => {
                a.intersection(b).is_empty()
            }
            // Cross-variant: disjoint unless one side is the full set
            _ => self.is_logically_empty() || other.is_logically_empty() || !(self.is_logically_full() || other.is_logically_full()),
        }
    }

    fn subset_of(&self, other: &Self) -> bool {
        match (self, other) {
            (IslandVersionSet::Semver(a), IslandVersionSet::Semver(b)) => a.subset_of(b),
            (IslandVersionSet::Pypi(a), IslandVersionSet::Pypi(b)) => a.subset_of(b),
            (IslandVersionSet::Cargo(a), IslandVersionSet::Cargo(b)) => a.subset_of(b),
            (IslandVersionSet::Exact(a), IslandVersionSet::Exact(b)) => {
                *a == a.intersection(b)
            }
            // Cross-variant: only if self is empty or other is full
            _ => self.is_logically_empty() || other.is_logically_full(),
        }
    }
}
