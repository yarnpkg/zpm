use serde_json::Value;
use spdx::{AdditionItem, Expression, LicenseItem, ParseMode};

/// The license of a package, as its manifest declares it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum License {
    /// A valid SPDX license expression
    Spdx {
        expression: String,

        /// The license identifier, when the expression is nothing more
        id: Option<String>,

        /// The `LicenseRef-` identifiers the expression mentions
        license_refs: Vec<String>,
    },

    /// Anything else (`UNLICENSED`, `SEE LICENSE IN LICENSE.md`, ...), as
    /// written
    Name(String),
}

/// Deprecated identifiers (`GPL-2.0`) and the `+` suffix on GNU licenses
/// (`GPL-2.0+`) are still valid SPDX, and common in older packages; the
/// other leniencies would rewrite what the package declares.
const PARSE_MODE: ParseMode = ParseMode {
    allow_deprecated: true,
    allow_postfix_plus_on_gpl: true,
    ..ParseMode::STRICT
};

impl License {
    pub fn parse(value: &str) -> License {
        let value
            = value.trim();

        let Ok(expression) = Expression::parse_mode(value, PARSE_MODE) else {
            return License::Name(value.to_string());
        };

        let mut license_refs
            = vec![];

        for requirement in expression.requirements() {
            // `AdditionRef-` identifiers only exist since SPDX 3
            if matches!(requirement.req.addition, Some(AdditionItem::Other(_))) {
                return License::Name(value.to_string());
            }

            if let LicenseItem::Other(license_ref) = &requirement.req.license {
                // A reference to a license defined in another document can't
                // be resolved in ours
                if license_ref.doc_ref.is_some() {
                    return License::Name(value.to_string());
                }

                license_refs.push(format!("LicenseRef-{}", license_ref.lic_ref));
            }
        }

        let is_single_id
            = license_refs.is_empty()
                && expression.requirements().count() == 1
                && value.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.');

        license_refs.sort();
        license_refs.dedup();

        License::Spdx {
            expression: value.to_string(),
            id: is_single_id.then(|| value.to_string()),
            license_refs,
        }
    }

    /// Reads the license declared by a package manifest: the `license`
    /// field, or the deprecated `licenses` array. Each of them can be a
    /// string or an object (`{"type": "MIT"}`).
    pub fn from_manifest(license: Option<&Value>, licenses: Option<&Value>) -> Option<License> {
        fn license_string(value: &Value) -> Option<String> {
            let value = match value {
                Value::String(value) => value.as_str(),
                Value::Object(object) => object.get("type")?.as_str()?,
                _ => return None,
            };

            let value
                = value.trim();

            (!value.is_empty()).then(|| value.to_string())
        }

        let mut values = match (license.and_then(license_string), licenses) {
            (Some(value), _)
                => vec![value],

            (None, Some(Value::Array(licenses)))
                => licenses.iter().filter_map(license_string).collect(),

            (None, _)
                => vec![],
        };

        values.dedup();

        let value = match values.len() {
            0 => return None,
            1 => values.pop()?,

            // The packages listing several licenses let their users pick
            // one, which the npm documentation writes as an `OR` expression
            _ => {
                let expressions
                    = values.iter()
                        .map(|value| License::parse(value))
                        .collect::<Vec<_>>();

                if !expressions.iter().all(|license| matches!(license, License::Spdx {..})) {
                    return Some(License::Name(values.join(" OR ")));
                }

                values.iter()
                    .zip(expressions)
                    .map(|(value, license)| match license {
                        License::Spdx {id: Some(_), ..} => value.clone(),
                        _ => format!("({})", value),
                    })
                    .collect::<Vec<_>>()
                    .join(" OR ")
            },
        };

        // Not a license, but the absence of any statement about it
        if value == "NOASSERTION" {
            return None;
        }

        Some(License::parse(&value))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::License;

    fn spdx(expression: &str, id: Option<&str>, license_refs: &[&str]) -> License {
        License::Spdx {
            expression: expression.to_string(),
            id: id.map(|id| id.to_string()),
            license_refs: license_refs.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn name(value: &str) -> License {
        License::Name(value.to_string())
    }

    #[test]
    fn test_parse() {
        let cases = [
            ("MIT", spdx("MIT", Some("MIT"), &[])),
            (" Apache-2.0 ", spdx("Apache-2.0", Some("Apache-2.0"), &[])),
            ("GPL-2.0", spdx("GPL-2.0", Some("GPL-2.0"), &[])),
            ("GPL-2.0+", spdx("GPL-2.0+", None, &[])),
            ("GPL-3.0-or-later", spdx("GPL-3.0-or-later", Some("GPL-3.0-or-later"), &[])),
            ("(MIT OR Apache-2.0)", spdx("(MIT OR Apache-2.0)", None, &[])),
            ("MIT AND BSD-3-Clause", spdx("MIT AND BSD-3-Clause", None, &[])),
            ("Apache-2.0 WITH LLVM-exception", spdx("Apache-2.0 WITH LLVM-exception", None, &[])),
            ("MIT OR LicenseRef-Custom", spdx("MIT OR LicenseRef-Custom", None, &["LicenseRef-Custom"])),
            ("UNLICENSED", name("UNLICENSED")),
            ("SEE LICENSE IN LICENSE.md", name("SEE LICENSE IN LICENSE.md")),
            ("mit", name("mit")),
            ("MIT/X11", name("MIT/X11")),
            ("DocumentRef-other:LicenseRef-Custom", name("DocumentRef-other:LicenseRef-Custom")),
            ("MIT WITH AdditionRef-Custom", name("MIT WITH AdditionRef-Custom")),
        ];

        for (value, expected) in cases {
            assert_eq!(License::parse(value), expected, "{}", value);
        }
    }

    #[test]
    fn test_from_manifest() {
        assert_eq!(License::from_manifest(Some(&json!("MIT")), None), Some(spdx("MIT", Some("MIT"), &[])));
        assert_eq!(License::from_manifest(Some(&json!({"type": "ISC", "url": "https://example.org"})), None), Some(spdx("ISC", Some("ISC"), &[])));
        assert_eq!(License::from_manifest(Some(&json!("")), None), None);
        assert_eq!(License::from_manifest(Some(&json!(42)), None), None);
        assert_eq!(License::from_manifest(Some(&json!("NOASSERTION")), None), None);
        assert_eq!(License::from_manifest(None, None), None);

        assert_eq!(
            License::from_manifest(None, Some(&json!([{"type": "MIT"}, {"type": "Apache-2.0 AND ISC"}]))),
            Some(spdx("MIT OR (Apache-2.0 AND ISC)", None, &[])),
        );

        assert_eq!(
            License::from_manifest(None, Some(&json!(["MIT", "Custom license"]))),
            Some(name("MIT OR Custom license")),
        );

        assert_eq!(
            License::from_manifest(Some(&json!("BSD-2-Clause")), Some(&json!(["MIT"]))),
            Some(spdx("BSD-2-Clause", Some("BSD-2-Clause"), &[])),
        );
    }
}
