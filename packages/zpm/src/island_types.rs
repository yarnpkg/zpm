use std::{fmt, str::FromStr};

use pubgrub::{Ranges, VersionSet};
use smallvec::SmallVec;
use zpm_primitives::{Ident, Locator, Reference};
use zpm_semver::pubgrub::PubgrubVersion;
use zpm_utils::ToFileString;

// ---------------------------------------------------------------------------
// IslandPackage — the pubgrub P type
// ---------------------------------------------------------------------------

/// What the solver picks a single version for: a package name and, for the
/// ecosystems whose packages can be installed in several versions at once,
/// the slot those versions compete for. None of the ecosystems supported so
/// far has slots: theirs is always empty, which leaves one version per name.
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

        if !self.slot.0.is_empty() {
            write!(f, "#{}", self.slot.0)?;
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
}

impl fmt::Display for IslandPackage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IslandPackage::Root => write!(f, "<root>"),
            IslandPackage::Named(key) => write!(f, "{}", key),
            IslandPackage::ExtraProxy { key, extra } |
            IslandPackage::ExtraFeature { key, extra } => write!(f, "{}[{}]", key, extra),
        }
    }
}

impl IslandPackage {
    pub fn key(&self) -> Option<&IslandPackageKey> {
        match self {
            IslandPackage::Root => None,
            IslandPackage::Named(key)
            | IslandPackage::ExtraProxy { key, .. }
            | IslandPackage::ExtraFeature { key, .. } => Some(key),
        }
    }

    pub fn ident(&self) -> Option<&Ident> {
        self.key().map(|key| &key.ident)
    }

    pub fn is_proxy(&self) -> bool {
        matches!(self, IslandPackage::ExtraProxy { .. } | IslandPackage::ExtraFeature { .. })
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

    /// The same version of the package, installed under another name.
    pub fn aliased_as(&self, ident: &Ident) -> Option<IslandVersion> {
        let reference
            = self.0.reference.aliasing(&self.0.ident)?;

        Some(IslandVersion(Locator::new(ident.clone(), reference)))
    }

    /// Whether the package is installed under another name than its own.
    pub fn is_alias(&self) -> bool {
        match &self.0.reference {
            Reference::Registry(params) => params.ident != self.0.ident,
            Reference::PypiRegistry(params) => params.ident != self.0.ident,
            _ => false,
        }
    }

    /// Extract a semver version from the inner locator's reference, if it has
    /// one (Shorthand or Registry references). Returns `None` for non-semver
    /// references, and for the aliases: their version is the one of another
    /// package, so the ranges on the name they're installed under must not
    /// accept them.
    pub fn version(&self) -> Option<zpm_semver::Version> {
        if self.is_alias() {
            return None;
        }

        match &self.0.reference {
            Reference::Shorthand(params) => Some(params.version.clone()),
            Reference::Registry(params) => Some(params.version.clone()),
            _ => None,
        }
    }

    /// The PEP 440 version of PyPI references without a pinned artifact;
    /// `None` for the aliases (cf `version`).
    pub fn pypi_version(&self) -> Option<pep440_rs::Version> {
        if self.is_alias() {
            return None;
        }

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

    /// The set of the given versions, the preferred ones first.
    pub fn exact(versions: impl IntoIterator<Item = IslandVersion>) -> IslandVersionSet {
        IslandVersionSet::Exact(ExactSet::OneOf(versions.into_iter().collect()))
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
        self.is_semver_empty() || self.is_exact_empty() || self.is_pypi_empty()
    }

    fn is_logically_full(&self) -> bool {
        self.is_semver_full() || self.is_exact_full() || self.is_pypi_full()
    }
}

impl PartialEq for IslandVersionSet {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (IslandVersionSet::Semver(a), IslandVersionSet::Semver(b)) => a == b,
            (IslandVersionSet::Pypi(a), IslandVersionSet::Pypi(b)) => a == b,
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
            (IslandVersionSet::Exact(a), IslandVersionSet::Exact(b)) => {
                *a == a.intersection(b)
            }
            // Cross-variant: only if self is empty or other is full
            _ => self.is_logically_empty() || other.is_logically_full(),
        }
    }
}
