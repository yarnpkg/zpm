//! CycloneDX 1.6 (https://cyclonedx.org/docs/1.6/json/)

use serde_json::{json, Map, Value};

use super::{component_ref, format_timestamp, Component, ComponentKind, License, Sbom, Source};

pub const SPEC_VERSION: &str = "1.6";

fn licenses(license: &License) -> Value {
    match license {
        License::Spdx {id: Some(id), ..} => json!([{"license": {"id": id}}]),
        License::Spdx {expression, ..} => json!([{"expression": expression}]),
        License::Name(name) => json!([{"license": {"name": name}}]),
    }
}

fn external_references(component: &Component) -> Vec<Value> {
    let mut references
        = vec![];

    if let Some(homepage) = &component.metadata.homepage {
        references.push(json!({"type": "website", "url": homepage}));
    }

    match &component.source {
        Some(Source::Git {url, commit}) => {
            references.push(json!({"type": "vcs", "url": format!("{}#{}", url, commit)}));
        },

        Some(Source::Registry(url) | Source::Url(url)) => {
            references.push(json!({"type": "distribution", "url": url}));
        },

        None => {},
    }

    if let Some(repository) = &component.metadata.repository {
        references.push(json!({"type": "vcs", "url": repository}));
    }

    if let Some(bugs) = &component.metadata.bugs {
        references.push(json!({"type": "issue-tracker", "url": bugs}));
    }

    references
}

fn component(locator_ref: String, component: &Component, is_subject: bool) -> Value {
    let mut object
        = Map::new();

    let component_type = match component.kind {
        _ if is_subject => "application",
        ComponentKind::Builtin => "platform",
        ComponentKind::Workspace | ComponentKind::Package => "library",
    };

    object.insert("type".to_string(), json!(component_type));
    object.insert("bom-ref".to_string(), json!(locator_ref));

    match component.ident.scope() {
        Some(scope) => {
            object.insert("group".to_string(), json!(scope));
            object.insert("name".to_string(), json!(component.ident.name()));
        },

        None => {
            object.insert("name".to_string(), json!(component.ident.as_str()));
        },
    }

    if let Some(version) = &component.version {
        object.insert("version".to_string(), json!(version));
    }

    if let Some(description) = &component.metadata.description {
        object.insert("description".to_string(), json!(description));
    }

    if !is_subject {
        object.insert("scope".to_string(), json!(if component.dev_only {"excluded"} else {"required"}));
    }

    if let Some(sha256) = &component.sha256 {
        object.insert("hashes".to_string(), json!([{"alg": "SHA-256", "content": sha256}]));
    }

    if let Some(license) = &component.metadata.license {
        object.insert("licenses".to_string(), licenses(license));
    }

    if let Some(purl) = &component.purl {
        object.insert("purl".to_string(), json!(purl));
    }

    if component.patched {
        object.insert("pedigree".to_string(), json!({"patches": [{"type": "unofficial"}]}));
    }

    let external_references
        = external_references(component);

    if !external_references.is_empty() {
        object.insert("externalReferences".to_string(), Value::Array(external_references));
    }

    Value::Object(object)
}

pub fn document(sbom: &Sbom, uuid: &uuid::Uuid) -> Value {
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
            .map(|locator| {
                let depends_on
                    = sbom.dependencies.get(locator)
                        .map(|dependencies| dependencies.keys().map(component_ref).collect::<Vec<_>>())
                        .unwrap_or_default();

                json!({"ref": component_ref(locator), "dependsOn": depends_on})
            })
            .collect::<Vec<_>>();

    json!({
        "$schema": "http://cyclonedx.org/schema/bom-1.6.schema.json",
        "bomFormat": "CycloneDX",
        "specVersion": SPEC_VERSION,
        "serialNumber": format!("urn:uuid:{}", uuid),
        "version": 1,
        "metadata": {
            "timestamp": format_timestamp(&sbom.timestamp),
            "tools": {
                "components": [{
                    "type": "application",
                    "name": "yarn",
                    "version": sbom.tool_version,
                }],
            },
            "component": subject,
        },
        "components": components,
        "dependencies": dependencies,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::sbom::tests::sample_sbom;

    #[test]
    fn test_document() {
        let document
            = super::document(&sample_sbom(true), &uuid::Uuid::nil());

        assert_eq!(document["bomFormat"], "CycloneDX");
        assert_eq!(document["specVersion"], "1.6");
        assert_eq!(document["serialNumber"], "urn:uuid:00000000-0000-0000-0000-000000000000");
        assert_eq!(document["metadata"]["timestamp"], "2023-11-14T22:13:20Z");
        assert_eq!(document["metadata"]["tools"]["components"][0]["name"], "yarn");
        assert_eq!(document["metadata"]["tools"]["components"][0]["version"], "6.0.0");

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

        assert_eq!(document["dependencies"], json!([
            {"ref": "@scope/lib@npm:1.2.3", "dependsOn": ["dep@npm:2.0.0-rc.1"]},
            {"ref": "dep@npm:2.0.0-rc.1", "dependsOn": []},
            {"ref": "my-app@workspace:my-app", "dependsOn": ["@scope/lib@npm:1.2.3", "tool@npm:1.0.0"]},
            {"ref": "tool@npm:1.0.0", "dependsOn": []},
        ]));
    }
}
