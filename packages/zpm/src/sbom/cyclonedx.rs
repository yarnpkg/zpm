//! CycloneDX 1.6 (https://cyclonedx.org/docs/1.6/json/), written with the
//! library of the CycloneDX project.

use cyclonedx_bom::{
    external_models::{date_time::DateTime, normalized_string::NormalizedString, spdx::SpdxExpression, uri::{Purl, Uri}},
    models::{
        bom::{Bom, SpecVersion, UrnUuid},
        code::{Patch, PatchClassification, Patches},
        component::{self, Classification, Components, Pedigree, Scope},
        dependency::{Dependencies, Dependency},
        external_reference::{ExternalReference, ExternalReferenceType, ExternalReferences},
        hash::{Hash, HashAlgorithm, HashValue, Hashes},
        license::{self, LicenseChoice, Licenses},
        metadata::Metadata,
        tool::Tools,
    },
};

use crate::error::Error;

use super::{component_ref, format_timestamp, Component, ComponentKind, License, Sbom, Source};

pub const SPEC_VERSION: SpecVersion = SpecVersion::V1_6;

fn license_choice(license: &License) -> LicenseChoice {
    match (license, license.spdx_id()) {
        (_, Some(id)) => LicenseChoice::License(license::License::license_id(id)),
        (License::Spdx(expression), None) => LicenseChoice::Expression(SpdxExpression::new(expression.as_ref())),
        (License::Name(name), None) => LicenseChoice::License(license::License::named_license(name)),
    }
}

fn external_references(component: &Component) -> Vec<ExternalReference> {
    let mut references
        = vec![];

    if let Some(homepage) = &component.metadata.homepage {
        references.push(ExternalReference::new(ExternalReferenceType::Website, Uri::new(homepage)));
    }

    match &component.source {
        Some(Source::Git {url, commit}) => {
            references.push(ExternalReference::new(ExternalReferenceType::Vcs, Uri::new(&format!("{}#{}", url, commit))));
        },

        Some(Source::Registry(url) | Source::Url(url)) => {
            references.push(ExternalReference::new(ExternalReferenceType::Distribution, Uri::new(url)));
        },

        None => {},
    }

    if let Some(repository) = &component.metadata.repository {
        references.push(ExternalReference::new(ExternalReferenceType::Vcs, Uri::new(repository)));
    }

    if let Some(bugs) = &component.metadata.bugs {
        references.push(ExternalReference::new(ExternalReferenceType::IssueTracker, Uri::new(bugs)));
    }

    references
}

fn component(bom_ref: String, component: &Component, is_subject: bool) -> component::Component {
    let classification = match component.kind {
        _ if is_subject => Classification::Application,
        ComponentKind::Builtin => Classification::Platform,
        ComponentKind::Workspace | ComponentKind::Package => Classification::Library,
    };

    let mut result
        = component::Component::new(classification, component.ident.name(), "", Some(bom_ref));

    result.group = component.ident.scope().map(NormalizedString::new);
    result.version = component.version.as_deref().map(NormalizedString::new);
    result.description = component.metadata.description.as_deref().map(NormalizedString::new);

    if !is_subject {
        result.scope = Some(if component.dev_only {Scope::Excluded} else {Scope::Required});
    }

    result.hashes = component.sha256.as_ref().map(|sha256| {
        Hashes(vec![Hash {alg: HashAlgorithm::SHA_256, content: HashValue(sha256.clone())}])
    });

    result.licenses = component.metadata.license.as_ref().map(|license| {
        Licenses(vec![license_choice(license)])
    });

    result.purl = component.purl.as_deref()
        .and_then(|purl| purl.parse::<Purl>().ok());

    if component.patched {
        result.pedigree = Some(Pedigree {
            ancestors: None,
            descendants: None,
            variants: None,
            commits: None,
            patches: Some(Patches(vec![Patch {patch_type: PatchClassification::Unofficial, diff: None, resolves: None}])),
            notes: None,
        });
    }

    let external_references
        = external_references(component);

    if !external_references.is_empty() {
        result.external_references = Some(ExternalReferences(external_references));
    }

    result
}

pub fn document(sbom: &Sbom, uuid: &uuid::Uuid) -> Result<Bom, Error> {
    let subject
        = component(component_ref(&sbom.subject), sbom.subject_component(), true);

    let components
        = sbom.components.iter()
            .filter(|(locator, _)| **locator != sbom.subject)
            .map(|(locator, data)| component(component_ref(locator), data, false))
            .collect::<Vec<_>>();

    // Every component is listed, so that those without dependencies are
    // explicitly known not to have any
    let dependencies
        = sbom.components.keys()
            .map(|locator| Dependency {
                dependency_ref: component_ref(locator),
                dependencies: sbom.dependencies.get(locator)
                    .map(|dependencies| dependencies.keys().map(component_ref).collect())
                    .unwrap_or_default(),
                provides: vec![],
            })
            .collect::<Vec<_>>();

    let tool
        = component::Component::new(Classification::Application, "yarn", &sbom.tool_version, None);

    let timestamp
        = DateTime::try_from(format_timestamp(&sbom.timestamp))
            .map_err(|error| Error::SerializationError(error.to_string()))?;

    let metadata = Metadata {
        timestamp: Some(timestamp),
        tools: Some(Tools::Object {services: None, components: Some(Components(vec![tool]))}),
        component: Some(subject),
        ..Metadata::default()
    };

    Ok(Bom {
        spec_version: SPEC_VERSION,
        serial_number: Some(UrnUuid::from(*uuid)),
        metadata: Some(metadata),
        components: Some(Components(components)),
        dependencies: Some(Dependencies(dependencies)),
        ..Bom::default()
    })
}

pub fn render(sbom: &Sbom, uuid: &uuid::Uuid) -> Result<String, Error> {
    let mut output
        = vec![];

    document(sbom, uuid)?
        .output_as_json(&mut output, SPEC_VERSION)
        .map_err(|error| Error::SerializationError(error.to_string()))?;

    Ok(String::from_utf8(output)?)
}

#[cfg(test)]
mod tests {
    use cyclonedx_bom::prelude::Validate;
    use serde_json::json;

    use crate::sbom::{tests::sample_sbom, License};

    use super::SPEC_VERSION;

    #[test]
    fn test_document() {
        let sbom
            = sample_sbom(true);

        let bom
            = super::document(&sbom, &uuid::Uuid::nil()).unwrap();

        let validation
            = bom.validate_version(SPEC_VERSION);

        assert!(validation.passed(), "{:?}", validation);

        let document: serde_json::Value
            = serde_json::from_str(&super::render(&sbom, &uuid::Uuid::nil()).unwrap()).unwrap();

        assert_eq!(document["bomFormat"], "CycloneDX");
        assert_eq!(document["specVersion"], "1.6");
        assert_eq!(document["serialNumber"], "urn:uuid:00000000-0000-0000-0000-000000000000");
        assert_eq!(document["metadata"]["timestamp"], "2023-11-14T22:13:20Z");
        assert_eq!(document["metadata"]["tools"], json!({"components": [{"type": "application", "name": "yarn", "version": "6.0.0"}]}));

        assert_eq!(document["metadata"]["component"], json!({
            "type": "application",
            "bom-ref": "my-app@workspace:my-app",
            "name": "my-app",
            "version": "1.0.0",
            "description": "An application",
            "licenses": [{"license": {"name": "UNLICENSED"}}],
        }));

        assert_eq!(document["components"], json!([{
            "type": "library",
            "bom-ref": "@scope/lib@npm:1.2.3",
            "group": "@scope",
            "name": "lib",
            "version": "1.2.3",
            "scope": "required",
            "licenses": [{"expression": "MIT OR Apache-2.0"}],
            "purl": "pkg:npm/%40scope/lib@1.2.3",
            "externalReferences": [
                {"type": "website", "url": "https://example.org/lib"},
                {"type": "distribution", "url": "https://registry.example.org/@scope/lib/-/lib-1.2.3.tgz"},
                {"type": "vcs", "url": "git+https://github.com/scope/lib.git"},
            ],
        }, {
            "type": "library",
            "bom-ref": "dep@npm:2.0.0-rc.1",
            "name": "dep",
            "version": "2.0.0-rc.1",
            "scope": "required",
            "licenses": [{"license": {"id": "ISC"}}],
            "purl": "pkg:npm/dep@2.0.0-rc.1",
        }, {
            "type": "library",
            "bom-ref": "tool@npm:1.0.0",
            "name": "tool",
            "version": "1.0.0",
            "scope": "excluded",
            "purl": "pkg:npm/tool@1.0.0",
        }]));

        // Components without dependencies are listed without any
        assert_eq!(document["dependencies"], json!([
            {"ref": "@scope/lib@npm:1.2.3", "dependsOn": ["dep@npm:2.0.0-rc.1"]},
            {"ref": "dep@npm:2.0.0-rc.1"},
            {"ref": "my-app@workspace:my-app", "dependsOn": ["@scope/lib@npm:1.2.3", "tool@npm:1.0.0"]},
            {"ref": "tool@npm:1.0.0"},
        ]));
    }

    #[test]
    fn test_validation() {
        // The other cases the document has to handle: patched packages,
        // hashes, licenses that are a single identifier with a `+`, and
        // license names which aren't valid SPDX
        let mut sbom
            = sample_sbom(false);

        for component in sbom.components.values_mut() {
            component.patched = true;
            component.sha256 = Some("0".repeat(64));
            component.metadata.license = Some(License::parse("GPL-2.0+"));
        }

        let bom
            = super::document(&sbom, &uuid::Uuid::nil()).unwrap();

        let validation
            = bom.validate_version(SPEC_VERSION);

        assert!(validation.passed(), "{:?}", validation);

        let document: serde_json::Value
            = serde_json::from_str(&super::render(&sbom, &uuid::Uuid::nil()).unwrap()).unwrap();

        assert_eq!(document["components"][0]["pedigree"], json!({"patches": [{"type": "unofficial"}]}));
        assert_eq!(document["components"][0]["hashes"], json!([{"alg": "SHA-256", "content": "0".repeat(64)}]));
        assert_eq!(document["components"][0]["licenses"], json!([{"license": {"id": "GPL-2.0-or-later"}}]));
    }
}
