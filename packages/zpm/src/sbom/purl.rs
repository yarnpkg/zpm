//! Package URLs (https://github.com/package-url/purl-spec), the identifiers
//! vulnerability databases and license scanners use to find packages.

use zpm_primitives::Ident;

/// Percent-encodes everything but the characters the purl specification
/// never requires to be encoded.
fn encode(value: &str) -> String {
    let mut encoded
        = String::with_capacity(value.len());

    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{:02X}", byte));
        }
    }

    encoded
}

/// `pkg:npm/%40scope/name@1.2.3`
pub fn npm(ident: &Ident, version: &str) -> String {
    match ident.scope() {
        Some(scope) => format!("pkg:npm/{}/{}@{}", encode(scope), encode(ident.name()), encode(version)),
        None => format!("pkg:npm/{}@{}", encode(ident.name()), encode(version)),
    }
}

/// `pkg:pypi/name@1.2.3`; the specification requires the name to be
/// lowercased, and its underscores to be replaced by dashes.
pub fn pypi(ident: &Ident, version: &str) -> String {
    let name
        = ident.as_str().to_ascii_lowercase().replace('_', "-");

    format!("pkg:pypi/{}@{}", encode(&name), encode(version))
}

/// `pkg:github/owner/repository@commit`; GitHub names aren't case
/// sensitive, so the specification requires them to be lowercased.
pub fn github(owner: &str, repository: &str, commit: &str) -> String {
    let repository
        = repository.strip_suffix(".git").unwrap_or(repository);

    format!("pkg:github/{}/{}@{}", encode(&owner.to_ascii_lowercase()), encode(&repository.to_ascii_lowercase()), encode(commit))
}

#[cfg(test)]
mod tests {
    use zpm_primitives::Ident;

    #[test]
    fn test_npm() {
        assert_eq!(super::npm(&Ident::new("lodash"), "4.17.21"), "pkg:npm/lodash@4.17.21");
        assert_eq!(super::npm(&Ident::new("@babel/core"), "7.0.0"), "pkg:npm/%40babel/core@7.0.0");
        assert_eq!(super::npm(&Ident::new("pkg"), "1.0.0-rc.1+build.5"), "pkg:npm/pkg@1.0.0-rc.1%2Bbuild.5");
    }

    #[test]
    fn test_pypi() {
        assert_eq!(super::pypi(&Ident::new("requests"), "2.31.0"), "pkg:pypi/requests@2.31.0");
        assert_eq!(super::pypi(&Ident::new("Typing_Extensions"), "4.0.0"), "pkg:pypi/typing-extensions@4.0.0");
        assert_eq!(super::pypi(&Ident::new("torch"), "2.1.0+cpu"), "pkg:pypi/torch@2.1.0%2Bcpu");
    }

    #[test]
    fn test_github() {
        assert_eq!(super::github("Owner", "Repo.git", "0123abcd"), "pkg:github/owner/repo@0123abcd");
    }
}
