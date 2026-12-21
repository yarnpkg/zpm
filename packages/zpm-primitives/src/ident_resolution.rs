use serde::Serialize;
use zpm_utils::{DataType, ToHumanString};

use crate::{Ident, Locator};

/// What a package gets for one of its peer dependencies: the package that
/// provides it, if any, and whether the peer is optional (in which case not
/// getting one is fine).
#[derive(Debug, Serialize)]
pub struct IdentResolution {
    pub ident: Ident,
    pub locator: Option<Locator>,
    pub optional: bool,
}

impl IdentResolution {
    pub fn new(ident: Ident, locator: Option<Locator>, optional: bool) -> IdentResolution {
        IdentResolution {
            ident,
            locator,
            optional,
        }
    }
}

impl ToHumanString for IdentResolution {
    fn to_print_string(&self) -> String {
        match (&self.locator, self.optional) {
            (Some(locator), _) => format!("{} → {}", self.ident.to_print_string(), locator.to_print_string()),
            (None, true) => format!("{} → not provided (optional)", self.ident.to_print_string()),
            (None, false) => format!("{} → {}", self.ident.to_print_string(), DataType::Error.colorize("✘")),
        }
    }
}
