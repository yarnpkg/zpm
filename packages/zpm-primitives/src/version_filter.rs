use zpm_macro_enum::zpm_enum;

use crate::{
    DescriptorError,
    Ident, IdentGlob,
};

#[zpm_enum(error = DescriptorError, or_else = |s| Err(DescriptorError::SyntaxError(s.to_string())))]
#[derive(Debug, Clone,)]
#[derive_variants(Debug, Clone)]
pub enum VersionFilter {
    #[pattern("(?<ident>@?[^@]+)")]
    #[to_file_string(|params| params.ident.to_file_string())]
    #[to_print_string(|params| params.ident.to_print_string())]
    Ident {
        ident: IdentGlob,
    },

    #[pattern("(?<ident>@?[^@]+)@(?<range>.*)")]
    #[to_file_string(|params| format!("{}@{}", params.ident.to_file_string(), params.range.to_file_string()))]
    #[to_print_string(|params| format!("{}@{}", params.ident.to_print_string(), params.range.to_print_string()))]
    Range {
        ident: IdentGlob,
        range: zpm_semver::Range,
    },
}

impl VersionFilter {
    /// The packages whose versions the filter may match.
    pub fn ident(&self) -> &IdentGlob {
        match self {
            VersionFilter::Ident(params) => &params.ident,
            VersionFilter::Range(params) => &params.ident,
        }
    }

    pub fn check(&self, ident: &Ident, version: &zpm_semver::Version) -> bool {
        match self {
            VersionFilter::Ident(params) => {
                params.ident.check(ident)
            },

            VersionFilter::Range(params) => {
                params.ident.check(ident) && params.range.check(version)
            },
        }
    }
}
