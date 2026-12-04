//! SPDX 2.3 (https://spdx.github.io/spdx-spec/v2.3/), written with the types
//! `serde-spdx` generates from the JSON schema of the specification.

use std::collections::{BTreeMap, BTreeSet};

use serde_spdx::spdx::v_2_3::{
    Spdx, SpdxBuilder, SpdxCreationInfo, SpdxItemHasExtractedLicensingInfos, SpdxItemPackages, SpdxItemPackagesBuilder,
    SpdxItemPackagesItemChecksums, SpdxItemPackagesItemExternalRefs, SpdxItemRelationships,
};
use zpm_parsers::JsonDocument;
use zpm_primitives::Locator;
use zpm_utils::{Hash64, ToFileString};

use crate::error::Error;

use super::{format_timestamp, Component, ComponentKind, DependencyKind, License, Sbom, Source};

pub const SPEC_VERSION: &str = "SPDX-2.3";

const NOASSERTION: &str = "NOASSERTION";

/// Turns a string into something that can be used in an SPDX identifier,
/// which may only contain letters, numbers, `.` and `-`.
fn sanitize(value: &str) -> String {
    let mut sanitized
        = String::with_capacity(value.len());

    for c in value.chars() {
        let c = match c.is_ascii_alphanumeric() || c == '.' {
            true => c,
            false => '-',
        };

        if c != '-' || (!sanitized.is_empty() && !sanitized.ends_with('-')) {
            sanitized.push(c);
        }
    }

    sanitized.trim_end_matches('-').to_string()
}

/// The identifier of a package; the hash of its locator keeps it unique
/// (aliases, patched packages, ...) and stable from one run to the next.
fn package_id(locator: &Locator, component: &Component) -> String {
    let mut id
        = format!("SPDXRef-Package-{}", sanitize(component.ident.as_str()));

    if let Some(version) = &component.version {
        id.push('-');
        id.push_str(&sanitize(version));
    }

    let hash
        = Hash64::from_string(locator).to_file_string();

    id.push('-');
    id.push_str(&hash[..10]);

    id
}

fn download_location(source: Option<&Source>) -> String {
    match source {
        Some(Source::Registry(url) | Source::Url(url)) => url.clone(),

        // <vcs_tool>+<transport>://<host_name>[/<path_to_repository>][@<revision>]
        Some(Source::Git {url, commit}) => match url.starts_with("git+") {
            true => format!("{}@{}", url, commit),
            false => format!("git+{}@{}", url, commit),
        },

        None => NOASSERTION.to_string(),
    }
}

/// Licenses that aren't on the SPDX License List must be declared in the
/// document, under a `LicenseRef-` identifier.
struct ExtractedLicenses {
    /// The identifier of each license that isn't an SPDX expression
    names: BTreeMap<String, String>,

    /// The licenses to declare in the document, by identifier
    declarations: BTreeMap<String, String>,
}

impl ExtractedLicenses {
    fn new<'a>(licenses: impl Iterator<Item = &'a License>) -> Self {
        let mut names
            = BTreeSet::new();
        let mut declarations
            = BTreeMap::new();

        for license in licenses {
            match license {
                License::Spdx(_) => {
                    for license_ref in license.license_refs() {
                        declarations.insert(license_ref.clone(), license_ref);
                    }
                },

                License::Name(name) => {
                    names.insert(name.clone());
                },
            }
        }

        let mut ids
            = BTreeMap::new();

        for name in names {
            let base_id = match sanitize(&name).as_str() {
                "" => "LicenseRef-Unknown".to_string(),
                sanitized => format!("LicenseRef-{}", sanitized),
            };

            let mut id
                = base_id.clone();

            for counter in 2.. {
                if !declarations.contains_key(&id) {
                    break;
                }

                id = format!("{}-{}", base_id, counter);
            }

            declarations.insert(id.clone(), name.clone());
            ids.insert(name, id);
        }

        Self {
            names: ids,
            declarations,
        }
    }

    fn license_declared(&self, license: Option<&License>) -> String {
        match license {
            Some(License::Spdx(expression)) => expression.as_ref().to_string(),
            Some(License::Name(name)) => self.names[name].clone(),
            None => NOASSERTION.to_string(),
        }
    }

    fn declarations(&self) -> Vec<SpdxItemHasExtractedLicensingInfos> {
        self.declarations.iter()
            .map(|(id, text)| SpdxItemHasExtractedLicensingInfos {
                license_id: id.clone(),
                name: Some(id.strip_prefix("LicenseRef-").filter(|_| id == text).unwrap_or(text).to_string()),
                extracted_text: text.clone(),
                comment: None,
                cross_refs: None,
                see_alsos: None,
            })
            .collect()
    }
}

fn build_error(error: impl std::fmt::Display) -> Error {
    Error::SerializationError(error.to_string())
}

fn package(id: &str, component: &Component, is_subject: bool, licenses: &ExtractedLicenses) -> Result<SpdxItemPackages, Error> {
    let purpose = match component.kind {
        _ if is_subject => "APPLICATION",
        ComponentKind::Builtin => "APPLICATION",
        ComponentKind::Workspace | ComponentKind::Package => "LIBRARY",
    };

    let mut package
        = SpdxItemPackagesBuilder::default();

    package
        .name(component.ident.as_str())
        .spdxid(id)
        .primary_package_purpose(purpose)
        .download_location(download_location(component.source.as_ref()))
        .files_analyzed(false)
        .license_concluded(NOASSERTION)
        .license_declared(licenses.license_declared(component.metadata.license.as_ref()))
        .copyright_text(NOASSERTION);

    if let Some(version) = &component.version {
        package.version_info(version);
    }

    if let Some(homepage) = &component.metadata.homepage {
        package.homepage(homepage);
    }

    if let Some(description) = &component.metadata.description {
        package.description(description);
    }

    if let Some(sha256) = &component.sha256 {
        package.checksums(vec![SpdxItemPackagesItemChecksums {
            algorithm: "SHA256".to_string(),
            checksum_value: sha256.clone(),
        }]);
    }

    if let Some(purl) = &component.purl {
        package.external_refs(vec![SpdxItemPackagesItemExternalRefs {
            reference_category: "PACKAGE-MANAGER".to_string(),
            reference_type: "purl".to_string(),
            reference_locator: purl.clone(),
            comment: None,
        }]);
    }

    package.build().map_err(build_error)
}

fn relationship(element: &str, relationship_type: &str, related_element: &str) -> SpdxItemRelationships {
    SpdxItemRelationships {
        spdx_element_id: element.to_string(),
        relationship_type: relationship_type.to_string(),
        related_spdx_element: related_element.to_string(),
        comment: None,
    }
}

pub fn document(sbom: &Sbom, uuid: &uuid::Uuid) -> Result<Spdx, Error> {
    let ids
        = sbom.components.iter()
            .map(|(locator, component)| (locator, package_id(locator, component)))
            .collect::<BTreeMap<_, _>>();

    let licenses
        = ExtractedLicenses::new(sbom.components.values().filter_map(|component| component.metadata.license.as_ref()));

    let subject
        = sbom.subject_component();
    let subject_id
        = &ids[&sbom.subject];

    let packages
        = sbom.components.iter()
            .map(|(locator, component)| package(&ids[locator], component, *locator == sbom.subject, &licenses))
            .collect::<Result<Vec<_>, _>>()?;

    let mut relationships
        = vec![relationship("SPDXRef-DOCUMENT", "DESCRIBES", subject_id)];

    for (locator, dependencies) in &sbom.dependencies {
        for (dependency, kind) in dependencies {
            relationships.push(match kind {
                DependencyKind::Production => relationship(&ids[locator], "DEPENDS_ON", &ids[dependency]),
                DependencyKind::Development => relationship(&ids[dependency], "DEV_DEPENDENCY_OF", &ids[locator]),
            });
        }
    }

    let (name, namespace_name) = match &subject.version {
        Some(version) => (format!("{}@{}", subject.ident.as_str(), version), format!("{}-{}", sanitize(subject.ident.as_str()), sanitize(version))),
        None => (subject.ident.as_str().to_string(), sanitize(subject.ident.as_str())),
    };

    let license_list_version
        = spdx::license_version().split('.').take(2).collect::<Vec<_>>().join(".");

    let creation_info = SpdxCreationInfo {
        created: format_timestamp(&sbom.timestamp),
        creators: vec![format!("Tool: yarn-{}", sbom.tool_version)],
        license_list_version: Some(license_list_version),
        comment: None,
    };

    let mut document
        = SpdxBuilder::default();

    document
        .spdx_version(SPEC_VERSION)
        .data_license("CC0-1.0")
        .spdxid("SPDXRef-DOCUMENT")
        .name(name)
        .document_namespace(format!("https://spdx.org/spdxdocs/{}-{}", namespace_name, uuid))
        .creation_info(creation_info)
        .document_describes(vec![subject_id.clone()])
        .packages(packages)
        .relationships(relationships);

    let extracted_licenses
        = licenses.declarations();

    if !extracted_licenses.is_empty() {
        document.has_extracted_licensing_infos(extracted_licenses);
    }

    document.build().map_err(build_error)
}

pub fn render(sbom: &Sbom, uuid: &uuid::Uuid) -> Result<String, Error> {
    Ok(JsonDocument::to_string_pretty(&document(sbom, uuid)?)?)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use serde_spdx::spdx::v_2_3::Spdx;

    use crate::sbom::{tests::sample_sbom, License};

    use super::{sanitize, ExtractedLicenses};

    #[test]
    fn test_sanitize() {
        assert_eq!(sanitize("@scope/name"), "scope-name");
        assert_eq!(sanitize("1.0.0+build.1"), "1.0.0-build.1");
        assert_eq!(sanitize("SEE LICENSE IN LICENSE.md"), "SEE-LICENSE-IN-LICENSE.md");
        assert_eq!(sanitize("--"), "");
    }

    #[test]
    fn test_extracted_licenses() {
        let licenses = [
            License::parse("MIT"),
            License::parse("Custom"),
            License::parse("MIT OR LicenseRef-Custom"),
            License::parse("Custom!"),
            License::parse("???"),
        ];

        let extracted
            = ExtractedLicenses::new(licenses.iter());

        assert_eq!(extracted.license_declared(Some(&licenses[0])), "MIT");
        assert_eq!(extracted.license_declared(Some(&licenses[1])), "LicenseRef-Custom-2");
        assert_eq!(extracted.license_declared(Some(&licenses[2])), "MIT OR LicenseRef-Custom");
        assert_eq!(extracted.license_declared(Some(&licenses[3])), "LicenseRef-Custom-3");
        assert_eq!(extracted.license_declared(Some(&licenses[4])), "LicenseRef-Unknown");
        assert_eq!(extracted.license_declared(None), "NOASSERTION");

        assert_eq!(serde_json::to_value(extracted.declarations()).unwrap(), json!([
            {"licenseId": "LicenseRef-Custom", "name": "Custom", "extractedText": "LicenseRef-Custom"},
            {"licenseId": "LicenseRef-Custom-2", "name": "Custom", "extractedText": "Custom"},
            {"licenseId": "LicenseRef-Custom-3", "name": "Custom!", "extractedText": "Custom!"},
            {"licenseId": "LicenseRef-Unknown", "name": "???", "extractedText": "???"},
        ]));
    }

    #[test]
    fn test_document() {
        let sbom
            = sample_sbom(true);

        let rendered
            = super::render(&sbom, &uuid::Uuid::nil()).unwrap();

        // The document reads back with the types generated from the schema
        let parsed: Spdx
            = serde_json::from_str(&rendered).unwrap();

        assert_eq!(parsed, super::document(&sbom, &uuid::Uuid::nil()).unwrap());

        let document: serde_json::Value
            = serde_json::from_str(&rendered).unwrap();

        assert_eq!(document["spdxVersion"], "SPDX-2.3");
        assert_eq!(document["dataLicense"], "CC0-1.0");
        assert_eq!(document["SPDXID"], "SPDXRef-DOCUMENT");
        assert_eq!(document["name"], "my-app@1.0.0");
        assert_eq!(document["documentNamespace"], "https://spdx.org/spdxdocs/my-app-1.0.0-00000000-0000-0000-0000-000000000000");
        assert_eq!(document["creationInfo"]["created"], "2023-11-14T22:13:20Z");
        assert_eq!(document["creationInfo"]["creators"], json!(["Tool: yarn-6.0.0"]));

        let packages
            = document["packages"].as_array().unwrap();

        let id_of = |name: &str| {
            packages.iter()
                .find(|package| package["name"] == name)
                .map(|package| package["SPDXID"].as_str().unwrap().to_string())
                .unwrap()
        };

        assert!(id_of("@scope/lib").starts_with("SPDXRef-Package-scope-lib-1.2.3-"));
        assert!(id_of("dep").starts_with("SPDXRef-Package-dep-2.0.0-rc.1-"));

        assert_eq!(document["documentDescribes"], json!([id_of("my-app")]));

        let scoped
            = packages.iter().find(|package| package["name"] == "@scope/lib").unwrap();

        assert_eq!(scoped, &json!({
            "name": "@scope/lib",
            "SPDXID": id_of("@scope/lib"),
            "versionInfo": "1.2.3",
            "primaryPackagePurpose": "LIBRARY",
            "downloadLocation": "https://registry.example.org/@scope/lib/-/lib-1.2.3.tgz",
            "filesAnalyzed": false,
            "homepage": "https://example.org/lib",
            "licenseConcluded": "NOASSERTION",
            "licenseDeclared": "MIT OR Apache-2.0",
            "copyrightText": "NOASSERTION",
            "externalRefs": [{
                "referenceCategory": "PACKAGE-MANAGER",
                "referenceType": "purl",
                "referenceLocator": "pkg:npm/%40scope/lib@1.2.3",
            }],
        }));

        let root
            = packages.iter().find(|package| package["name"] == "my-app").unwrap();

        assert_eq!(root["primaryPackagePurpose"], "APPLICATION");
        assert_eq!(root["licenseDeclared"], "LicenseRef-UNLICENSED");
        assert_eq!(root["downloadLocation"], "NOASSERTION");

        let tool
            = packages.iter().find(|package| package["name"] == "tool").unwrap();

        assert_eq!(tool["licenseDeclared"], "NOASSERTION");

        assert_eq!(document["relationships"], json!([
            {"spdxElementId": "SPDXRef-DOCUMENT", "relationshipType": "DESCRIBES", "relatedSpdxElement": id_of("my-app")},
            {"spdxElementId": id_of("@scope/lib"), "relationshipType": "DEPENDS_ON", "relatedSpdxElement": id_of("dep")},
            {"spdxElementId": id_of("my-app"), "relationshipType": "DEPENDS_ON", "relatedSpdxElement": id_of("@scope/lib")},
            {"spdxElementId": id_of("tool"), "relationshipType": "DEV_DEPENDENCY_OF", "relatedSpdxElement": id_of("my-app")},
        ]));

        assert_eq!(document["hasExtractedLicensingInfos"], json!([
            {"licenseId": "LicenseRef-UNLICENSED", "name": "UNLICENSED", "extractedText": "UNLICENSED"},
        ]));
    }
}
