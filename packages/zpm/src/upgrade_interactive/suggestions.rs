//! What the dependencies could be upgraded to: the newest version their range
//! accepts, and their latest release, both resolved like `yarn up` resolves
//! the upgrades it makes (and so with the same registries, minimal age, and
//! preapproved packages), and both declared with the modifier of the current
//! range.

use zpm_primitives::{Descriptor, Ident, Range};
use zpm_semver::RangeKind;

use crate::descriptor_loose::{LooseDescriptor, LooseResolution, ResolveOptions, UpgradeRequest};
use crate::error::Error;
use crate::install::InstallContext;
use crate::report::strip_ansi_codes;

use super::model::{suggested_range, Cell, Suggestion};

/// The modifier of a range written as a version (`^1.2.3`, `~1.2`, `1.2.3`,
/// `npm:other@^1.2.3`, ...), which the suggestions keep. Other ranges
/// (`>=1.2.3`, `1.x`, tags, ...) don't have one; their suggestions get the
/// default modifier of the project.
pub fn range_modifier(ident: &Ident, range: &Range) -> Option<RangeKind> {
    let unpatched
        = Descriptor::new(ident.clone(), range.clone())
            .unpatched()
            .range
            .clone();

    let semver_range = match &unpatched {
        Range::Builtin(params) => params.range.clone(),
        range => range.to_semver_range()?,
    };

    let source
        = semver_range.source.as_str();

    let (kind, version) = if let Some(version) = source.strip_prefix('^') {
        (RangeKind::Caret, version)
    } else if let Some(version) = source.strip_prefix('~') {
        (RangeKind::Tilde, version)
    } else {
        (RangeKind::Exact, source)
    };

    let (version, prerelease) = match version.split_once('-') {
        Some((version, prerelease)) => (version, Some(prerelease)),
        None => (version, None),
    };

    if prerelease.is_some_and(|prerelease| prerelease.is_empty() || prerelease.contains(char::is_whitespace)) {
        return None;
    }

    let components: Vec<&str>
        = version.split('.').collect();

    let is_version = (1..=3).contains(&components.len())
        && components.iter().all(|component| !component.is_empty() && component.bytes().all(|byte| byte.is_ascii_digit()));

    is_version.then_some(kind)
}

fn make_cell(ident: &Ident, current: &Range, result: Result<Option<LooseResolution>, Error>) -> Cell {
    match result {
        Ok(Some(resolution)) => match suggested_range(ident, current, &resolution) {
            Some(range) => Cell::Suggestion(Suggestion {range, resolution}),
            None => Cell::Empty,
        },

        Ok(None) => Cell::Empty,

        Err(error) => Cell::Failed(strip_ansi_codes(&error.to_string())),
    }
}

/**
 * Resolve what the Range and Latest columns of a row suggest. The options
 * must carry the modifier of the current range (`range_modifier`, or the
 * default one of the project).
 */
pub async fn fetch_cells(context: &InstallContext<'_>, options: &ResolveOptions, ident: &Ident, range: &Range) -> (Cell, Cell) {
    // Patches wrap whatever version gets selected; they don't change which
    let declared
        = Descriptor::new(ident.clone(), range.clone())
            .unpatched()
            .clone();

    let (newest, latest) = futures::join!(
        LooseDescriptor::resolve_newest_in_range(context, options, &declared),
        LooseDescriptor::resolve_upgrade(context, options, &declared, &UpgradeRequest::Latest),
    );

    let range_cell
        = make_cell(ident, range, newest);
    let latest_cell
        = make_cell(ident, range, latest.map(Some));

    // When the range already accepts the latest release, there's nothing
    // more to offer
    let latest_cell = match (&range_cell, latest_cell) {
        (Cell::Suggestion(newest), Cell::Suggestion(latest)) if newest.range == latest.range => Cell::Empty,
        (_, latest_cell) => latest_cell,
    };

    (range_cell, latest_cell)
}

#[cfg(test)]
mod tests {
    use zpm_primitives::{Ident, Range};
    use zpm_semver::RangeKind;
    use zpm_utils::FromFileString;

    use super::range_modifier;

    fn modifier(name: &str, range: &str) -> Option<RangeKind> {
        range_modifier(&Ident::new(name), &Range::from_file_string(range).unwrap())
    }

    #[test]
    fn reads_the_modifier_of_the_ranges_written_as_versions() {
        assert_eq!(modifier("no-deps", "^1.2.3"), Some(RangeKind::Caret));
        assert_eq!(modifier("no-deps", "~1.2.3"), Some(RangeKind::Tilde));
        assert_eq!(modifier("no-deps", "1.2.3"), Some(RangeKind::Exact));
        assert_eq!(modifier("no-deps", "^1.2"), Some(RangeKind::Caret));
        assert_eq!(modifier("no-deps", "1"), Some(RangeKind::Exact));
        assert_eq!(modifier("no-deps", "^1.0.0-rc.1"), Some(RangeKind::Caret));
    }

    #[test]
    fn reads_the_modifier_through_what_wraps_the_range() {
        assert_eq!(modifier("aliased", "npm:no-deps@~1.2.3"), Some(RangeKind::Tilde));
        assert_eq!(modifier("no-deps", "npm:1.2.3"), Some(RangeKind::Exact));
        assert_eq!(modifier("no-deps", "patch:no-deps@npm%3A~1.0.0#./my.patch"), Some(RangeKind::Tilde));
        assert_eq!(modifier("from-jsr", "jsr:~1.0.0"), Some(RangeKind::Tilde));
        assert_eq!(modifier("@yarnpkg/node", "builtin:^22.0.0"), Some(RangeKind::Caret));
    }

    #[test]
    fn doesnt_read_a_modifier_from_the_other_ranges() {
        assert_eq!(modifier("no-deps", ">=1.2.3"), None);
        assert_eq!(modifier("no-deps", "1.x"), None);
        assert_eq!(modifier("no-deps", "^1.0.0 || ^2.0.0"), None);
        assert_eq!(modifier("no-deps", "latest"), None);
        assert_eq!(modifier("no-deps", "npm:other@next"), None);
    }
}
