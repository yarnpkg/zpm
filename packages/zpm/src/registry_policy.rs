//! Settings whose value depends on the registry a request goes to and on
//! the package it's about (which registry serves a package, the
//! credentials to send, the age its releases must have, ...).
//!
//! The configuration lets them be set by `sourceRules` (per registry) and
//! `packageRules` (per package), both of which can be restricted to an
//! ecosystem. All ecosystems read them the same way: starting from their
//! default, the source rules apply first, then the package rules; within
//! each, the last matching rule that sets the value wins.

use zpm_config::{Configuration, PackageRule, SourceRule};
use zpm_primitives::EcosystemName;
use zpm_primitives::Ident;

pub struct RegistryPolicy<'a> {
    config: &'a Configuration,
    ecosystem: EcosystemName,
    registry_matches: fn(filter: &str, registry: &str) -> bool,
}

impl<'a> RegistryPolicy<'a> {
    /// The policy of an ecosystem. Ecosystems don't write the address of
    /// their registries the same way, so each tells how a `registryFilter`
    /// compares to them.
    pub fn new(config: &'a Configuration, ecosystem: EcosystemName, registry_matches: fn(filter: &str, registry: &str) -> bool) -> Self {
        Self {
            config,
            ecosystem,
            registry_matches,
        }
    }

    fn ecosystem_matches(&self, filter: Option<EcosystemName>) -> bool {
        filter.map_or(true, |filter| filter == self.ecosystem)
    }

    /// The source rules that apply to a registry, in order.
    pub fn source_rules<'b>(&'b self, registry: &'b str) -> impl Iterator<Item = &'a SourceRule> + 'b {
        self.config.settings.source_rules.iter().filter(move |rule| {
            self.ecosystem_matches(rule.ecosystem_filter.value)
                && rule.registry_filter.value.as_ref().map_or(true, |filter| (self.registry_matches)(filter, registry))
        })
    }

    /// The package rules that apply to a package, in order. Without a
    /// package, only the rules that apply to all of them do.
    pub fn package_rules<'b>(&'b self, ident: Option<&'b Ident>) -> impl Iterator<Item = &'a PackageRule> + 'b {
        self.config.settings.package_rules.iter().filter(move |rule| {
            self.ecosystem_matches(rule.ecosystem_filter.value)
                && rule.package_filter.value.as_ref().map_or(true, |filter| ident.is_some_and(|ident| filter.check(ident)))
        })
    }

    /// The value of a setting for a package, from the package rules only
    /// (for the settings read before the registry is known, starting with
    /// the registry itself).
    pub fn for_package<T>(&self, ident: Option<&Ident>, default: T, from_package_rule: impl Fn(&'a PackageRule) -> Option<T>) -> T {
        self.package_rules(ident)
            .filter_map(from_package_rule)
            .last()
            .unwrap_or(default)
    }

    /// The value of a setting for a request to a registry about a package.
    pub fn for_request<T>(&self, registry: &str, ident: Option<&Ident>, default: T, from_source_rule: impl Fn(&'a SourceRule) -> Option<T>, from_package_rule: impl Fn(&'a PackageRule) -> Option<T>) -> T {
        let value = self.source_rules(registry)
            .filter_map(from_source_rule)
            .last()
            .unwrap_or(default);

        self.for_package(ident, value, from_package_rule)
    }
}
