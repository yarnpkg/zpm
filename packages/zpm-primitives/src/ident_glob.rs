use globset::{Glob, GlobBuilder, GlobMatcher};
use zpm_utils::{DataType, FromFileString, ToFileString, ToHumanString, impl_file_string_from_str, impl_file_string_serialization};

use crate::Ident;

#[derive(Debug, Clone)]
pub struct IdentGlob {
    pub glob: Glob,
    pub matcher: GlobMatcher,
}

impl IdentGlob {
    pub fn new(raw: &str) -> Result<Self, globset::Error> {
        let actual_raw = match raw {
            "*" => "**",
            _ => raw,
        };

        let glob = GlobBuilder::new(actual_raw)
            .literal_separator(false)
            .build()?;

        let matcher
            = glob.compile_matcher();

        Ok(Self {glob, matcher})
    }

    pub fn check(&self, ident: &Ident) -> bool {
        self.matcher.is_match(ident.as_str())
    }

    /// Return the only ident a pattern without wildcard can match, or
    /// `None` when the pattern has wildcards.
    pub fn as_ident(&self) -> Option<Ident> {
        let raw
            = self.glob.glob();

        match raw.contains(['*', '?', '[', ']', '{', '}', '\\']) {
            true => None,
            false => Some(Ident::new(raw)),
        }
    }
}

impl FromFileString for IdentGlob {
    type Error = globset::Error;

    fn from_file_string(src: &str) -> Result<Self, Self::Error> {
        Ok(Self::new(src)?)
    }
}

impl ToFileString for IdentGlob {
    fn to_file_string(&self) -> String {
        self.glob.glob().to_string()
    }
}

impl ToHumanString for IdentGlob {
    fn to_print_string(&self) -> String {
        DataType::Ident.colorize(&self.to_file_string())
    }
}

impl_file_string_from_str!(IdentGlob);
impl_file_string_serialization!(IdentGlob);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_as_ident() {
        assert_eq!(IdentGlob::new("pkg-utils").unwrap().as_ident(), Some(Ident::new("pkg-utils")));
        assert_eq!(IdentGlob::new("@scope/pkg.utils").unwrap().as_ident(), Some(Ident::new("@scope/pkg.utils")));

        assert_eq!(IdentGlob::new("*").unwrap().as_ident(), None);
        assert_eq!(IdentGlob::new("@scope/*").unwrap().as_ident(), None);
        assert_eq!(IdentGlob::new("pkg-?").unwrap().as_ident(), None);
        assert_eq!(IdentGlob::new("pkg-{a,b}").unwrap().as_ident(), None);
        assert_eq!(IdentGlob::new("pkg-[ab]").unwrap().as_ident(), None);
    }
}
