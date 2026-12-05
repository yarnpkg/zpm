use spdx::{expression::ExpressionReq, AdditionItem, Expression, LicenseItem, LicenseReq, ParseMode};

/// The license of a package, as its manifest declares it.
#[derive(Clone, Debug, PartialEq)]
pub enum License {
    /// A valid SPDX license expression, which keeps the expression as
    /// written (`as_ref`)
    Spdx(Expression),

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

/// Whether the document we generate can reference the license.
fn is_resolvable(requirement: &LicenseReq) -> bool {
    // `AdditionRef-` identifiers only exist since SPDX 3
    if matches!(requirement.addition, Some(AdditionItem::Other(_))) {
        return false;
    }

    // A reference to a license defined in another document can't be
    // resolved in ours
    !matches!(&requirement.license, LicenseItem::Other(license_ref) if license_ref.doc_ref.is_some())
}

impl License {
    pub fn parse(value: &str) -> License {
        let value
            = value.trim();

        match Expression::parse_mode(value, PARSE_MODE) {
            Ok(expression) if expression.requirements().all(|requirement| is_resolvable(&requirement.req)) => {
                License::Spdx(expression)
            },

            _ => {
                License::Name(value.to_string())
            },
        }
    }

    /// The license identifier, when the expression is a single license
    /// (without `+` or exception). The parser reads the `+` suffix on GNU
    /// licenses as their `-or-later` variant.
    pub fn spdx_id(&self) -> Option<&'static str> {
        let License::Spdx(expression) = self else {
            return None;
        };

        let mut requirements
            = expression.requirements();

        match (requirements.next(), requirements.next()) {
            (Some(ExpressionReq {req: LicenseReq {license: LicenseItem::Spdx {id, or_later: false}, addition: None}, ..}), None) => Some(id.name),
            _ => None,
        }
    }

    /// The `LicenseRef-` identifiers the expression mentions, sorted.
    pub fn license_refs(&self) -> Vec<String> {
        let License::Spdx(expression) = self else {
            return vec![];
        };

        let mut license_refs
            = expression.requirements()
                .filter_map(|requirement| match &requirement.req.license {
                    LicenseItem::Other(license_ref) => Some(format!("LicenseRef-{}", license_ref.lic_ref)),
                    LicenseItem::Spdx {..} => None,
                })
                .collect::<Vec<_>>();

        license_refs.sort();
        license_refs.dedup();

        license_refs
    }

    /// Reads the license declared by a package manifest: its `license`
    /// field or, when it has none, its deprecated `licenses` array.
    pub fn from_manifest(license: Option<&str>, licenses: &[&str]) -> Option<License> {
        let mut values = match license.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => vec![value],
            None => licenses.iter().map(|value| value.trim()).filter(|value| !value.is_empty()).collect(),
        };

        values.dedup();

        let license = match values.as_slice() {
            [] => return None,

            // Not a license, but the absence of any statement about it
            ["NOASSERTION"] => return None,

            [value] => License::parse(value),

            // The packages listing several licenses let their users pick
            // one, which the npm documentation writes as an `OR` expression
            _ => {
                let licenses
                    = values.iter()
                        .map(|value| License::parse(value))
                        .collect::<Vec<_>>();

                if licenses.iter().any(|license| matches!(license, License::Name(_))) {
                    return Some(License::Name(values.join(" OR ")));
                }

                let expression
                    = values.iter()
                        .zip(&licenses)
                        .map(|(value, license)| match license.spdx_id() {
                            Some(_) => value.to_string(),
                            None => format!("({})", value),
                        })
                        .collect::<Vec<_>>()
                        .join(" OR ");

                License::parse(&expression)
            },
        };

        Some(license)
    }
}

#[cfg(test)]
mod tests {
    use super::License;

    /// The license as written, whether it's an SPDX expression, its license
    /// identifier (when a single one), and its `LicenseRef-` identifiers.
    fn describe(license: &License) -> (String, bool, Option<&'static str>, Vec<String>) {
        let value = match license {
            License::Spdx(expression) => expression.as_ref(),
            License::Name(name) => name.as_str(),
        };

        (value.to_string(), matches!(license, License::Spdx(_)), license.spdx_id(), license.license_refs())
    }

    #[test]
    fn test_parse() {
        let cases: &[(&str, &str, Option<&str>, &[&str])] = &[
            ("MIT", "MIT", Some("MIT"), &[]),
            (" Apache-2.0 ", "Apache-2.0", Some("Apache-2.0"), &[]),
            ("GPL-2.0", "GPL-2.0", Some("GPL-2.0"), &[]),
            ("GPL-2.0+", "GPL-2.0+", Some("GPL-2.0-or-later"), &[]),
            ("GPL-3.0-or-later", "GPL-3.0-or-later", Some("GPL-3.0-or-later"), &[]),
            ("Apache-2.0+", "Apache-2.0+", None, &[]),
            ("(MIT)", "(MIT)", Some("MIT"), &[]),
            ("(MIT OR Apache-2.0)", "(MIT OR Apache-2.0)", None, &[]),
            ("MIT AND BSD-3-Clause", "MIT AND BSD-3-Clause", None, &[]),
            ("Apache-2.0 WITH LLVM-exception", "Apache-2.0 WITH LLVM-exception", None, &[]),
            ("MIT OR LicenseRef-Custom", "MIT OR LicenseRef-Custom", None, &["LicenseRef-Custom"]),
            ("LicenseRef-B AND (LicenseRef-A OR LicenseRef-B)", "LicenseRef-B AND (LicenseRef-A OR LicenseRef-B)", None, &["LicenseRef-A", "LicenseRef-B"]),
        ];

        for (value, expression, id, license_refs) in cases {
            let expected
                = (expression.to_string(), true, *id, license_refs.iter().map(|s| s.to_string()).collect::<Vec<_>>());

            assert_eq!(describe(&License::parse(value)), expected, "{}", value);
        }

        let names = [
            "UNLICENSED",
            "SEE LICENSE IN LICENSE.md",
            "mit",
            "MIT/X11",
            "DocumentRef-other:LicenseRef-Custom",
            "MIT WITH AdditionRef-Custom",
        ];

        for value in names {
            assert_eq!(License::parse(value), License::Name(value.to_string()), "{}", value);
        }
    }

    #[test]
    fn test_from_manifest() {
        let read = |license: Option<&str>, licenses: &[&str]| {
            License::from_manifest(license, licenses).map(|license| {
                let (value, is_spdx, ..) = describe(&license);
                (value, is_spdx)
            })
        };

        assert_eq!(read(Some("MIT"), &[]), Some(("MIT".to_string(), true)));
        assert_eq!(read(Some(" "), &[]), None);
        assert_eq!(read(Some("NOASSERTION"), &[]), None);
        assert_eq!(read(None, &[]), None);

        assert_eq!(read(None, &["MIT", "Apache-2.0 AND ISC"]), Some(("MIT OR (Apache-2.0 AND ISC)".to_string(), true)));
        assert_eq!(read(None, &["MIT", "MIT"]), Some(("MIT".to_string(), true)));
        assert_eq!(read(None, &["MIT", "Custom license"]), Some(("MIT OR Custom license".to_string(), false)));
        assert_eq!(read(Some("BSD-2-Clause"), &["MIT"]), Some(("BSD-2-Clause".to_string(), true)));
    }
}
