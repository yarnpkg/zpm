use serde::Serialize;
use zpm_utils::ToHumanString;

use crate::{Descriptor, Locator};

#[derive(Debug, Serialize)]
pub struct DescriptorResolution {
    pub descriptor: Descriptor,
    pub locator: Locator,
}

impl DescriptorResolution {
    pub fn new(descriptor: Descriptor, locator: Locator) -> DescriptorResolution {
        DescriptorResolution {
            descriptor,
            locator,
        }
    }
}

impl ToHumanString for DescriptorResolution {
    fn to_print_string(&self) -> String {
        // The range says it all when it's a range of the package it resolved
        // to. It doesn't for a dependency that resolved to a package of
        // another name (the platform variant of the one it declares).
        if self.descriptor.ident == self.locator.ident {
            format!("{} (via {})", self.locator.to_print_string(), self.descriptor.range.to_print_string())
        } else {
            format!("{} (via {})", self.locator.to_print_string(), self.descriptor.to_print_string())
        }
    }
}
