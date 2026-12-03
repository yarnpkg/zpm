//! Software Bill of Materials (`yarn info --sbom`).
//!
//! The dependency tree is first turned into an [`Sbom`], which lists the
//! packages (one per package version, virtual instances being collapsed into
//! the package they come from) and the dependencies between them; the
//! [`cyclonedx`] and [`spdx`] modules then write it in their own format.

use std::{collections::BTreeMap, str::FromStr};

use chrono::{DateTime, Utc};
use sha1::Digest;
use zpm_parsers::JsonDocument;
use zpm_primitives::{Ident, Locator};
use zpm_utils::ToFileString;

use crate::error::Error;

pub mod collect;
pub mod cyclonedx;
pub mod license;
pub mod metadata;
pub mod purl;
pub mod spdx;

pub use license::License;
pub use metadata::PackageMetadata;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SbomFormat {
    #[default]
    CycloneDx,
    Spdx,
}

impl FromStr for SbomFormat {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "cyclonedx"
                => Ok(Self::CycloneDx),

            "spdx"
                => Ok(Self::Spdx),

            _
                => Err(Error::InvalidSbomFormat(s.to_string())),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DependencyKind {
    /// Declared in the `devDependencies` of a workspace (and nowhere else in
    /// its manifest)
    Development,

    Production,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentKind {
    Workspace,
    Package,

    /// The runtimes Yarn provides itself (`@yarnpkg/node`, ...)
    Builtin,
}

/// Where a package is downloaded from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A package registry, along with the URL of the package archive
    Registry(String),

    /// A git repository, at the given commit
    Git {url: String, commit: String},

    /// An archive downloaded from an arbitrary URL
    Url(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    pub kind: ComponentKind,

    /// The name of the package, which differs from the name it's installed
    /// under for aliases (`foo@npm:bar@1.0.0`)
    pub ident: Ident,
    pub version: Option<String>,

    pub purl: Option<String>,
    pub source: Option<Source>,

    /// The SHA-256 of the package archive, when what Yarn keeps of it is the
    /// archive as it was distributed
    pub sha256: Option<String>,

    /// Whether the package is modified by a patch (`patch:` protocol)
    pub patched: bool,

    /// Whether the package is only needed by the development dependencies
    /// of the workspaces (and thus never at runtime)
    pub dev_only: bool,

    pub metadata: PackageMetadata,
}

impl Component {
    pub fn new(kind: ComponentKind, ident: Ident) -> Self {
        Self {
            kind,
            ident,
            version: None,
            purl: None,
            source: None,
            sha256: None,
            patched: false,
            dev_only: false,
            metadata: PackageMetadata::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sbom {
    /// The version of Yarn generating the document
    pub tool_version: String,

    pub timestamp: DateTime<Utc>,

    /// Whether the document must be reproducible (`SOURCE_DATE_EPOCH`); its
    /// unique identifiers are then derived from its content rather than
    /// randomly generated.
    pub reproducible: bool,

    /// The workspace the document is about; also listed in `components`
    pub subject: Locator,

    /// The packages, keyed by their physical locator
    pub components: BTreeMap<Locator, Component>,

    /// The dependencies of each package, between physical locators
    pub dependencies: BTreeMap<Locator, BTreeMap<Locator, DependencyKind>>,
}

impl Sbom {
    pub fn subject_component(&self) -> &Component {
        &self.components[&self.subject]
    }

    pub fn render(&self, format: SbomFormat) -> Result<String, Error> {
        let build = |uuid: &uuid::Uuid| match format {
            SbomFormat::CycloneDx => cyclonedx::document(self, uuid),
            SbomFormat::Spdx => spdx::document(self, uuid),
        };

        // A reproducible document can't get a random identifier; it gets
        // one derived from everything else it contains instead
        let uuid = if self.reproducible {
            let draft
                = JsonDocument::to_string(&build(&uuid::Uuid::nil()))?;

            derive_uuid(draft.as_bytes())
        } else {
            uuid::Uuid::new_v4()
        };

        let mut output
            = JsonDocument::to_string_pretty(&build(&uuid))?;

        output.push('\n');

        Ok(output)
    }
}

/// Returns the reference identifying the given package within a document.
/// Locators are unique and don't change from one run to the next.
pub fn component_ref(locator: &Locator) -> String {
    locator.to_file_string()
}

/// The time the document is generated at: `SOURCE_DATE_EPOCH` when set (cf
/// https://reproducible-builds.org/specs/source-date-epoch/), the current
/// time otherwise. Precision is limited to seconds, as SPDX requires.
pub fn document_timestamp(source_date_epoch: Option<&str>) -> Result<(DateTime<Utc>, bool), Error> {
    let source_date_epoch
        = source_date_epoch.map(str::trim).filter(|value| !value.is_empty());

    if let Some(value) = source_date_epoch {
        let timestamp
            = value.parse::<i64>().ok()
                .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
                .ok_or_else(|| Error::InvalidSourceDateEpoch(value.to_string()))?;

        return Ok((timestamp, true));
    }

    let now
        = Utc::now();

    let timestamp
        = DateTime::from_timestamp(now.timestamp(), 0)
            .unwrap_or(now);

    Ok((timestamp, false))
}

pub fn format_timestamp(timestamp: &DateTime<Utc>) -> String {
    timestamp.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// A name-based (version 5) UUID for the given content.
fn derive_uuid(content: &[u8]) -> uuid::Uuid {
    let mut hasher
        = sha1::Sha1::new();

    // Arbitrary namespace, so that the UUIDs don't collide with those other
    // tools would derive from the same content
    hasher.update(uuid::uuid!("5d0d2d4e-7f9e-4a5c-9b8e-7a7e5c1f3b21").as_bytes());
    hasher.update(content);

    let digest
        = hasher.finalize();

    let mut bytes
        = [0u8; 16];

    bytes.copy_from_slice(&digest[..16]);

    uuid::Builder::from_sha1_bytes(bytes).into_uuid()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;

    use zpm_primitives::{Ident, Locator};
    use zpm_utils::FromFileString;

    use super::*;

    pub fn locator(value: &str) -> Locator {
        Locator::from_file_string(value).unwrap()
    }

    /// A small project: a workspace depending on a scoped package (itself
    /// depending on another package) and, for development only, on a
    /// package without any metadata.
    pub fn sample_sbom(reproducible: bool) -> Sbom {
        let root
            = locator("my-app@workspace:my-app");
        let scoped
            = locator("@scope/lib@npm:1.2.3");
        let dep
            = locator("dep@npm:2.0.0-rc.1");
        let tool
            = locator("tool@npm:1.0.0");

        let mut root_component
            = Component::new(ComponentKind::Workspace, Ident::new("my-app"));

        root_component.version = Some("1.0.0".to_string());
        root_component.metadata.description = Some("An application".to_string());
        root_component.metadata.license = Some(License::parse("UNLICENSED"));

        let mut scoped_component
            = Component::new(ComponentKind::Package, Ident::new("@scope/lib"));

        scoped_component.version = Some("1.2.3".to_string());
        scoped_component.purl = Some("pkg:npm/%40scope/lib@1.2.3".to_string());
        scoped_component.source = Some(Source::Registry("https://registry.example.org/@scope/lib/-/lib-1.2.3.tgz".to_string()));
        scoped_component.metadata.license = Some(License::parse("MIT OR Apache-2.0"));
        scoped_component.metadata.homepage = Some("https://example.org/lib".to_string());
        scoped_component.metadata.repository = Some("git+https://github.com/scope/lib.git".to_string());

        let mut dep_component
            = Component::new(ComponentKind::Package, Ident::new("dep"));

        dep_component.version = Some("2.0.0-rc.1".to_string());
        dep_component.purl = Some("pkg:npm/dep@2.0.0-rc.1".to_string());
        dep_component.metadata.license = Some(License::parse("ISC"));

        let mut tool_component
            = Component::new(ComponentKind::Package, Ident::new("tool"));

        tool_component.version = Some("1.0.0".to_string());
        tool_component.purl = Some("pkg:npm/tool@1.0.0".to_string());
        tool_component.dev_only = true;

        let components = BTreeMap::from([
            (root.clone(), root_component),
            (scoped.clone(), scoped_component),
            (dep.clone(), dep_component),
            (tool.clone(), tool_component),
        ]);

        let dependencies = BTreeMap::from([
            (root.clone(), BTreeMap::from([
                (scoped.clone(), DependencyKind::Production),
                (tool.clone(), DependencyKind::Development),
            ])),
            (scoped.clone(), BTreeMap::from([
                (dep.clone(), DependencyKind::Production),
            ])),
        ]);

        Sbom {
            tool_version: "6.0.0".to_string(),
            timestamp: DateTime::from_timestamp(1700000000, 0).unwrap(),
            reproducible,
            subject: root,
            components,
            dependencies,
        }
    }

    #[test]
    fn test_format_parsing() {
        assert_eq!(SbomFormat::from_str("cyclonedx").unwrap(), SbomFormat::CycloneDx);
        assert_eq!(SbomFormat::from_str("spdx").unwrap(), SbomFormat::Spdx);
        assert!(SbomFormat::from_str("CycloneDX").is_err());
        assert!(SbomFormat::from_str("swid").is_err());
    }

    #[test]
    fn test_document_timestamp() {
        let (timestamp, reproducible)
            = document_timestamp(Some("1700000000")).unwrap();

        assert!(reproducible);
        assert_eq!(format_timestamp(&timestamp), "2023-11-14T22:13:20Z");

        let (_, reproducible)
            = document_timestamp(Some("")).unwrap();

        assert!(!reproducible);

        let (_, reproducible)
            = document_timestamp(None).unwrap();

        assert!(!reproducible);

        assert!(document_timestamp(Some("yesterday")).is_err());
        assert!(document_timestamp(Some("1.5")).is_err());
    }

    #[test]
    fn test_reproducible_rendering() {
        for format in [SbomFormat::CycloneDx, SbomFormat::Spdx] {
            let sbom
                = sample_sbom(true);

            let first
                = sbom.render(format).unwrap();
            let second
                = sbom.render(format).unwrap();

            assert_eq!(first, second);

            // The identifier still depends on the content
            let mut other
                = sample_sbom(true);

            other.timestamp = DateTime::from_timestamp(1700000001, 0).unwrap();

            assert_ne!(first, other.render(format).unwrap());
        }
    }

    #[test]
    fn test_random_identifiers() {
        for format in [SbomFormat::CycloneDx, SbomFormat::Spdx] {
            let sbom
                = sample_sbom(false);

            assert_ne!(sbom.render(format).unwrap(), sbom.render(format).unwrap());
        }
    }
}
