//! State of the upgrade interface, independent from cursive so that it can be
//! tested on its own: the dependencies the project declares (one row per name
//! and range), what each of them could be upgraded to, and what's selected.

use std::collections::BTreeMap;

use zpm_primitives::{Descriptor, Ident, Range};
use zpm_utils::{FromFileString, Path, ToFileString};

use crate::declarations::{Declaration, DeclarationSource};
use crate::descriptor_loose::LooseResolution;
use crate::error::Error;

/// The three versions offered for each dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    /// The range it's declared with, which stays as it is
    Current,

    /// The newest version that range accepts
    Range,

    /// The latest release
    Latest,
}

impl Column {
    pub const ALL: [Column; 3] = [Column::Current, Column::Range, Column::Latest];

    pub fn title(self) -> &'static str {
        match self {
            Column::Current => "Current",
            Column::Range => "Range",
            Column::Latest => "Latest",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// The range the declarations of the row get when it's selected,
    /// including the patch that wraps them, if any
    pub range: Range,

    /// What that range resolved to, which the install then uses
    pub resolution: LooseResolution,
}

/// What the Range or Latest column of a row shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cell {
    Loading,

    /// Nothing better than the current range
    Empty,

    Suggestion(Suggestion),

    /// The range couldn't be resolved; the message tells why
    Failed(String),
}

impl Cell {
    pub fn suggestion(&self) -> Option<&Suggestion> {
        match self {
            Cell::Suggestion(suggestion) => Some(suggestion),
            _ => None,
        }
    }
}

/// The declarations of a same dependency with a same range, across the
/// workspaces and the profiles. The entries of the catalogs get their own
/// rows: they're upgraded on their own (by `yarn up --catalog`), and only
/// change when the user asks for that catalog in particular.
#[derive(Debug, Clone)]
pub struct Row {
    pub ident: Ident,

    /// The range as it's declared, patch included
    pub range: Range,

    /// The catalog that declares it, for the entries of a catalog
    pub catalog: Option<String>,

    pub declarations: Vec<Declaration>,

    pub range_cell: Cell,
    pub latest_cell: Cell,

    pub selection: Column,
}

impl Row {
    pub fn new(ident: Ident, range: Range, catalog: Option<String>) -> Self {
        Self {
            ident,
            range,
            catalog,
            declarations: vec![],
            range_cell: Cell::Loading,
            latest_cell: Cell::Loading,
            selection: Column::Current,
        }
    }

    pub fn descriptor(&self) -> Descriptor {
        Descriptor::new(self.ident.clone(), self.range.clone())
    }

    pub fn is_patched(&self) -> bool {
        matches!(self.range, Range::Patch(_))
    }

    pub fn cell(&self, column: Column) -> Option<&Cell> {
        match column {
            Column::Current => None,
            Column::Range => Some(&self.range_cell),
            Column::Latest => Some(&self.latest_cell),
        }
    }

    pub fn suggestion(&self, column: Column) -> Option<&Suggestion> {
        self.cell(column).and_then(Cell::suggestion)
    }

    pub fn is_loading(&self) -> bool {
        self.range_cell == Cell::Loading || self.latest_cell == Cell::Loading
    }

    /// Rows only show while they're loading, and then if they have
    /// something to say: an upgrade, or an error.
    pub fn is_listed(&self) -> bool {
        self.is_loading() || [&self.range_cell, &self.latest_cell].iter().any(|cell| !matches!(cell, Cell::Empty))
    }

    /// The columns the selection of the row can move to, in order.
    pub fn selectable_columns(&self) -> Vec<Column> {
        Column::ALL.into_iter()
            .filter(|column| *column == Column::Current || self.suggestion(*column).is_some())
            .collect()
    }

    /// The labels shown next to the name of the dependency, when its row
    /// isn't a regular declaration.
    pub fn tags(&self) -> Vec<String> {
        let mut tags
            = vec![];

        match self.catalog.as_deref() {
            Some("default") => tags.push("catalog".to_string()),
            Some(catalog) => tags.push(format!("catalog:{}", catalog)),
            None => {},
        }

        if self.is_patched() {
            tags.push("patched".to_string());
        }

        tags
    }
}

/// The range a dependency selects versions with, as the columns show it:
/// without the patch it may be wrapped in (which an upgrade keeps), and
/// without the protocol of the registry it's implicitly fetched from.
pub fn display_range(ident: &Ident, range: &Range) -> String {
    Descriptor::new(ident.clone(), range.clone())
        .unpatched()
        .range
        .to_anonymous_range()
        .to_file_string()
}

/// The version a range starts from (`1.2.0` for `^1.2.0`, `~1.2.0`, or
/// `npm:other@1.2.0`), for the ranges that are written that way.
fn base_version(ident: &Ident, range: &Range) -> Option<zpm_semver::Version> {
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
        = semver_range.source.trim_start_matches(['^', '~']);

    zpm_semver::Version::from_file_string(source).ok()
}

/// The range to declare instead of `current` for the resolution of an
/// upgrade, if it's worth suggesting: not the same as `current`, and not
/// older. The patch that wraps the current range, if any, keeps wrapping
/// the new one.
pub fn suggested_range(ident: &Ident, current: &Range, resolution: &LooseResolution) -> Option<Range> {
    let range = resolution.descriptor.range
        .to_anonymous_range()
        .replacing(current);

    if display_range(ident, &range) == display_range(ident, current) {
        return None;
    }

    if let (Some(current_version), Some(version)) = (base_version(ident, current), base_version(ident, &range)) && version < current_version {
        return None;
    }

    Some(range)
}

/// Whether a range selects among the versions of a package, which is what
/// upgrades are about. The other ranges (workspaces, git repositories,
/// paths, references to a catalog, ...) don't have anything to upgrade to.
pub fn is_upgradable(ident: &Ident, range: &Range) -> bool {
    let descriptor
        = Descriptor::new(ident.clone(), range.clone());

    matches!(descriptor.unpatched().range,
        Range::AnonymousSemver(_) |
        Range::AnonymousTag(_) |
        Range::RegistrySemver(_) |
        Range::RegistryTag(_) |
        Range::JsrSemver(_) |
        Range::JsrTag(_) |
        Range::Builtin(_)
    )
}

/**
 * Build the rows of the interface from what the project declares: one row
 * per dependency and range, sorted by name. The declarations that don't
 * have anything to upgrade to, and those of the workspaces of the project
 * (which aren't fetched from anywhere), don't get any.
 */
pub fn build_rows(declarations: Vec<Declaration>, is_workspace: impl Fn(&Ident) -> bool) -> Vec<Row> {
    let mut rows: BTreeMap<(Ident, String, Option<String>), Row>
        = BTreeMap::new();

    for declaration in declarations {
        let is_upgradable = declaration.qualified_range()
            .is_ok_and(|range| is_upgradable(&declaration.ident, &range));

        if !is_upgradable || is_workspace(&declaration.ident) {
            continue;
        }

        let catalog = match &declaration.source {
            DeclarationSource::Catalog(name) => Some(name.clone()),
            DeclarationSource::Manifest(_) | DeclarationSource::CargoManifest(_) | DeclarationSource::Profile(_) => None,
        };

        let key
            = (declaration.ident.clone(), declaration.range.to_file_string(), catalog.clone());

        rows.entry(key)
            .or_insert_with(|| Row::new(declaration.ident.clone(), declaration.range.clone(), catalog))
            .declarations
            .push(declaration);
    }

    rows.into_values().collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Install,
    Abort,
}

#[derive(Default)]
pub struct Model {
    pub project_name: String,
    pub rows: Vec<Row>,

    /// The names of the workspaces, by the path of their manifest
    pub workspace_names: BTreeMap<Path, String>,

    /// The row the cursor is on (an index in `rows`, of a listed row)
    pub cursor: Option<usize>,

    pub outcome: Option<Outcome>,
}

impl Model {
    pub fn new(project_name: String, rows: Vec<Row>, workspace_names: BTreeMap<Path, String>) -> Self {
        let mut model = Self {
            project_name,
            rows,
            workspace_names,
            cursor: None,
            outcome: None,
        };

        model.cursor = model.listed_rows().first().copied();
        model
    }

    /// The rows shown in the list, as indices in `rows`.
    pub fn listed_rows(&self) -> Vec<usize> {
        self.rows.iter()
            .enumerate()
            .filter(|(_, row)| row.is_listed())
            .map(|(index, _)| index)
            .collect()
    }

    pub fn loading_count(&self) -> usize {
        self.rows.iter().filter(|row| row.is_loading()).count()
    }

    pub fn upgradable_count(&self) -> usize {
        self.rows.iter()
            .filter(|row| row.range_cell.suggestion().is_some() || row.latest_cell.suggestion().is_some())
            .count()
    }

    pub fn cursor_row(&self) -> Option<&Row> {
        self.cursor.map(|index| &self.rows[index])
    }

    /// The position of the cursor in the list.
    pub fn cursor_position(&self, listed: &[usize]) -> Option<usize> {
        listed.iter().position(|index| Some(*index) == self.cursor)
    }

    /// Moves the cursor by `delta` rows of the list; past one end, it goes
    /// around to the other one when `wrap` is set, and stops otherwise.
    pub fn move_cursor(&mut self, delta: isize, wrap: bool) {
        let listed
            = self.listed_rows();

        if listed.is_empty() {
            self.cursor = None;
            return;
        }

        let position = self.cursor_position(&listed)
            .unwrap_or(0) as isize;

        let count
            = listed.len() as isize;

        let target = if wrap {
            (position + delta).rem_euclid(count)
        } else {
            (position.saturating_add(delta)).clamp(0, count - 1)
        };

        self.cursor = Some(listed[target as usize]);
    }

    /// Moves the selection of the row under the cursor to the next column
    /// that has something to select, going around like Yarn 4 does.
    pub fn cycle_selection(&mut self, delta: isize) {
        let Some(index) = self.cursor else {
            return;
        };

        let row
            = &mut self.rows[index];

        let columns
            = row.selectable_columns();

        let position = columns.iter()
            .position(|column| *column == row.selection)
            .unwrap_or(0) as isize;

        row.selection = columns[(position + delta).rem_euclid(columns.len() as isize) as usize];
    }

    /// Selects the same column on every row; the rows that don't have
    /// anything in it get the closest column that does (the latest release
    /// of a dependency that's already on the newest version of its range is
    /// the same as the newest version of its range).
    pub fn select_all(&mut self, column: Column) {
        for row in &mut self.rows {
            let fallbacks: &[Column] = match column {
                Column::Current => &[],
                Column::Range => &[Column::Range],
                Column::Latest => &[Column::Latest, Column::Range],
            };

            row.selection = fallbacks.iter()
                .copied()
                .find(|column| row.suggestion(*column).is_some())
                .unwrap_or(Column::Current);
        }
    }

    /// Records what the Range and Latest columns of a row suggest, once
    /// they're resolved. A row left with nothing to suggest disappears from
    /// the list, and the cursor moves to the next one if it was on it.
    pub fn set_cells(&mut self, index: usize, range_cell: Cell, latest_cell: Cell) {
        let Some(row) = self.rows.get_mut(index) else {
            return;
        };

        row.range_cell = range_cell;
        row.latest_cell = latest_cell;

        if !row.selectable_columns().contains(&row.selection) {
            row.selection = Column::Current;
        }

        if self.cursor == Some(index) && !self.rows[index].is_listed() {
            let listed
                = self.listed_rows();

            self.cursor = listed.iter()
                .find(|listed| **listed > index)
                .or_else(|| listed.last())
                .copied();
        }

        if self.cursor.is_none() {
            self.cursor = self.listed_rows().first().copied();
        }
    }

    /// The rows whose selection isn't their current range, with the
    /// suggestion selected for them.
    pub fn selected_suggestions(&self) -> Vec<(&Row, &Suggestion)> {
        self.rows.iter()
            .filter_map(|row| Some((row, row.suggestion(row.selection)?)))
            .collect()
    }

    /// The new range of each declaration whose row got upgraded, unless it
    /// already has it.
    pub fn changes(&self) -> Result<Vec<(&Declaration, Range)>, Error> {
        let mut changes
            = Vec::new();

        for (row, suggestion) in self.selected_suggestions() {
            for declaration in &row.declarations {
                if let Some(range) = declaration.range_change(&suggestion.resolution.descriptor.range)? {
                    changes.push((declaration, range));
                }
            }
        }

        Ok(changes)
    }

    /// Where the dependency of a row is declared, for the user to know what
    /// upgrading it changes.
    pub fn describe_declarations(&self, row: &Row) -> Vec<String> {
        row.declarations.iter()
            .map(|declaration| match &declaration.source {
                DeclarationSource::Manifest(kind) => {
                    let workspace = self.workspace_names.get(&declaration.file_path)
                        .cloned()
                        .unwrap_or_else(|| declaration.file_path.to_file_string());

                    format!("{} ({})", workspace, kind.to_str())
                },

                DeclarationSource::CargoManifest(table) => {
                    format!("{} ({})", declaration.file_path.to_file_string(), table)
                },

                DeclarationSource::Profile(profile) => {
                    format!("profile {}", profile)
                },

                DeclarationSource::Catalog(catalog) => {
                    format!("catalog {}", catalog)
                },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use zpm_primitives::{Descriptor, Ident, Range};
    use zpm_utils::{FromFileString, Path, ToFileString};

    use crate::declarations::{Declaration, DeclarationSource};
    use crate::descriptor_loose::LooseResolution;
    use crate::manifest::HardDependencyKind;

    use super::{build_rows, display_range, suggested_range, Cell, Column, Model, Row, Suggestion};

    fn declaration(source: DeclarationSource, file: &str, name: &str, range: &str) -> Declaration {
        Declaration {
            source,
            workspace: None,
            file_path: Path::try_from(file).unwrap(),
            field_path: zpm_parsers::Path::from_segments(vec![name.to_string()]),
            ident: Ident::new(name),
            range: Range::from_file_string(range).unwrap(),
            scope: Default::default(),
        }
    }

    fn dependency(file: &str, name: &str, range: &str) -> Declaration {
        declaration(DeclarationSource::Manifest(HardDependencyKind::Dependency), file, name, range)
    }

    fn resolution(name: &str, range: &str) -> LooseResolution {
        LooseResolution {
            descriptor: Descriptor::new(Ident::new(name), Range::from_file_string(range).unwrap()),
            locator: None,
        }
    }

    fn suggest(name: &str, current: &str, resolved: &str) -> Option<String> {
        suggested_range(&Ident::new(name), &Range::from_file_string(current).unwrap(), &resolution(name, resolved))
            .map(|range| range.to_file_string())
    }

    fn suggestion(name: &str, range: &str) -> Cell {
        Cell::Suggestion(Suggestion {
            range: Range::from_file_string(range).unwrap(),
            resolution: resolution(name, range),
        })
    }

    fn rows(declarations: Vec<Declaration>) -> Vec<(String, String, Option<String>, usize)> {
        build_rows(declarations, |ident| ident.as_str() == "my-workspace")
            .into_iter()
            .map(|row| (row.ident.to_file_string(), row.range.to_file_string(), row.catalog.clone(), row.declarations.len()))
            .collect()
    }

    fn model(rows: Vec<Row>) -> Model {
        Model::new("project".to_string(), rows, BTreeMap::new())
    }

    fn row(name: &str, range: &str, range_cell: Cell, latest_cell: Cell) -> Row {
        let mut row
            = Row::new(Ident::new(name), Range::from_file_string(range).unwrap(), None);

        row.range_cell = range_cell;
        row.latest_cell = latest_cell;
        row
    }

    #[test]
    fn groups_the_declarations_by_name_and_range() {
        let declarations = vec![
            dependency("/project/package.json", "no-deps", "^1.0.0"),
            dependency("/project/packages/a/package.json", "no-deps", "^1.0.0"),
            dependency("/project/packages/b/package.json", "no-deps", "^2.0.0"),
            dependency("/project/packages/b/package.json", "left-pad", "^1.0.0"),
            declaration(DeclarationSource::Profile("default".to_string()), "/project/.yarnrc.yml", "no-deps", "^1.0.0"),
        ];

        assert_eq!(rows(declarations), vec![
            ("left-pad".to_string(), "^1.0.0".to_string(), None, 1),
            ("no-deps".to_string(), "^1.0.0".to_string(), None, 3),
            ("no-deps".to_string(), "^2.0.0".to_string(), None, 1),
        ]);
    }

    #[test]
    fn lists_the_entries_of_each_catalog_on_their_own() {
        let declarations = vec![
            dependency("/project/package.json", "react", "^18.0.0"),
            dependency("/project/package.json", "left-pad", "catalog:"),
            declaration(DeclarationSource::Catalog("default".to_string()), "/project/.yarnrc.yml", "left-pad", "^1.0.0"),
            declaration(DeclarationSource::Catalog("legacy".to_string()), "/project/.yarnrc.yml", "react", "^18.0.0"),
        ];

        assert_eq!(rows(declarations), vec![
            ("left-pad".to_string(), "^1.0.0".to_string(), Some("default".to_string()), 1),
            ("react".to_string(), "^18.0.0".to_string(), None, 1),
            ("react".to_string(), "^18.0.0".to_string(), Some("legacy".to_string()), 1),
        ]);
    }

    #[test]
    fn skips_the_declarations_without_versions_to_upgrade_to() {
        let declarations = vec![
            dependency("/project/package.json", "my-workspace", "^1.0.0"),
            dependency("/project/package.json", "other-workspace", "workspace:^"),
            dependency("/project/package.json", "from-git", "https://github.com/yarnpkg/zpm.git"),
            dependency("/project/package.json", "from-folder", "file:./folder"),
            dependency("/project/package.json", "linked", "link:./folder"),
            dependency("/project/package.json", "from-catalog", "catalog:legacy"),
            dependency("/project/package.json", "aliased", "npm:other@^1.0.0"),
            dependency("/project/package.json", "tagged", "next"),
            dependency("/project/package.json", "patched", "patch:patched@npm%3A^1.0.0#./my.patch"),
            dependency("/project/package.json", "@yarnpkg/node", "builtin:^22.0.0"),
            dependency("/project/package.json", "from-jsr", "jsr:^1.0.0"),
        ];

        let names: Vec<String> = rows(declarations).into_iter()
            .map(|(name, _, _, _)| name)
            .collect();

        assert_eq!(names, vec!["@yarnpkg/node", "aliased", "from-jsr", "patched", "tagged"]);
    }

    #[test]
    fn keeps_what_wraps_the_versions_in_the_suggestions() {
        assert_eq!(suggest("no-deps", "^1.0.0", "npm:^2.0.0"), Some("^2.0.0".to_string()));
        assert_eq!(suggest("no-deps", "~1.0.0", "npm:~1.0.1"), Some("~1.0.1".to_string()));
        assert_eq!(suggest("no-deps", "1.0.0", "npm:1.1.0"), Some("1.1.0".to_string()));

        // Aliases keep the package they point to
        assert_eq!(suggest("aliased", "npm:no-deps@^1.0.0", "npm:no-deps@^2.0.0"), Some("npm:no-deps@^2.0.0".to_string()));

        // Patches keep being applied
        assert_eq!(suggest("no-deps", "patch:no-deps@npm%3A^1.0.0#./my.patch", "npm:^2.0.0"), Some(Range::from_file_string("patch:no-deps@^2.0.0#./my.patch").unwrap().to_file_string()));

        assert_eq!(suggest("from-jsr", "jsr:^1.0.0", "jsr:^1.1.0"), Some("jsr:^1.1.0".to_string()));
        assert_eq!(suggest("@yarnpkg/node", "builtin:^22.0.0", "builtin:^24.1.0"), Some("builtin:^24.1.0".to_string()));
    }

    #[test]
    fn leaves_out_what_isnt_an_upgrade() {
        assert_eq!(suggest("no-deps", "^1.1.0", "npm:^1.1.0"), None);
        assert_eq!(suggest("no-deps", "npm:^1.1.0", "npm:^1.1.0"), None);
        assert_eq!(suggest("no-deps", "patch:no-deps@npm%3A^1.1.0#./my.patch", "npm:^1.1.0"), None);

        // What a minimal age keeps from resolving the declared version isn't
        // something to go back to
        assert_eq!(suggest("no-deps", "^1.1.0", "npm:^1.0.1"), None);
    }

    #[test]
    fn shows_the_ranges_without_their_patch() {
        assert_eq!(display_range(&Ident::new("no-deps"), &Range::from_file_string("patch:no-deps@npm%3A^1.0.0#./my.patch").unwrap()), "^1.0.0");
        assert_eq!(display_range(&Ident::new("no-deps"), &Range::from_file_string("npm:^1.0.0").unwrap()), "^1.0.0");
        assert_eq!(display_range(&Ident::new("aliased"), &Range::from_file_string("npm:no-deps@^1.0.0").unwrap()), "npm:no-deps@^1.0.0");
    }

    #[test]
    fn moves_the_cursor_around_the_listed_rows() {
        let mut model = model(vec![
            row("a", "^1.0.0", suggestion("a", "^1.1.0"), Cell::Empty),
            row("b", "^1.0.0", Cell::Empty, Cell::Empty),
            row("c", "^1.0.0", Cell::Loading, Cell::Loading),
        ]);

        assert_eq!(model.listed_rows(), vec![0, 2]);
        assert_eq!(model.cursor, Some(0));

        model.move_cursor(1, true);
        assert_eq!(model.cursor, Some(2));

        model.move_cursor(1, true);
        assert_eq!(model.cursor, Some(0));

        model.move_cursor(-1, true);
        assert_eq!(model.cursor, Some(2));

        model.move_cursor(10, false);
        assert_eq!(model.cursor, Some(2));

        model.move_cursor(-10, false);
        assert_eq!(model.cursor, Some(0));
    }

    #[test]
    fn moves_the_cursor_off_the_rows_that_have_nothing_to_suggest() {
        let mut model = model(vec![
            row("a", "^1.0.0", Cell::Loading, Cell::Loading),
            row("b", "^1.0.0", Cell::Loading, Cell::Loading),
            row("c", "^1.0.0", Cell::Loading, Cell::Loading),
        ]);

        model.move_cursor(1, true);
        assert_eq!(model.cursor, Some(1));

        model.set_cells(1, Cell::Empty, Cell::Empty);
        assert_eq!(model.cursor, Some(2));

        model.set_cells(2, Cell::Empty, Cell::Empty);
        assert_eq!(model.cursor, Some(0));

        model.set_cells(0, Cell::Empty, Cell::Empty);
        assert_eq!(model.cursor, None);
    }

    #[test]
    fn cycles_through_the_columns_that_have_something_to_select() {
        let mut model = model(vec![
            row("a", "^1.0.0", suggestion("a", "^1.1.0"), suggestion("a", "^2.0.0")),
            row("b", "^1.1.0", Cell::Empty, suggestion("b", "^2.0.0")),
        ]);

        model.cycle_selection(1);
        assert_eq!(model.rows[0].selection, Column::Range);

        model.cycle_selection(1);
        assert_eq!(model.rows[0].selection, Column::Latest);

        model.cycle_selection(1);
        assert_eq!(model.rows[0].selection, Column::Current);

        model.cycle_selection(-1);
        assert_eq!(model.rows[0].selection, Column::Latest);

        model.move_cursor(1, true);

        model.cycle_selection(1);
        assert_eq!(model.rows[1].selection, Column::Latest);

        model.cycle_selection(1);
        assert_eq!(model.rows[1].selection, Column::Current);
    }

    #[test]
    fn selects_a_column_on_every_row() {
        let mut model = model(vec![
            row("a", "^1.0.0", suggestion("a", "^1.1.0"), suggestion("a", "^2.0.0")),
            row("b", "^1.1.0", Cell::Empty, suggestion("b", "^2.0.0")),
            row("c", "^1.0.0", suggestion("c", "^1.1.0"), Cell::Empty),
            row("d", "^1.0.0", Cell::Loading, Cell::Loading),
        ]);

        let selections = |model: &Model| model.rows.iter().map(|row| row.selection).collect::<Vec<_>>();

        model.select_all(Column::Latest);
        assert_eq!(selections(&model), vec![Column::Latest, Column::Latest, Column::Range, Column::Current]);

        model.select_all(Column::Range);
        assert_eq!(selections(&model), vec![Column::Range, Column::Current, Column::Range, Column::Current]);

        model.select_all(Column::Current);
        assert_eq!(selections(&model), vec![Column::Current, Column::Current, Column::Current, Column::Current]);
    }

    #[test]
    fn changes_every_declaration_of_the_upgraded_rows() {
        let mut rows
            = build_rows(vec![
                dependency("/project/package.json", "no-deps", "^1.0.0"),
                dependency("/project/packages/a/package.json", "no-deps", "^1.0.0"),
                dependency("/project/packages/a/package.json", "left-pad", "^1.0.0"),
            ], |_| false);

        rows[0].range_cell = Cell::Empty;
        rows[0].latest_cell = suggestion("left-pad", "^2.0.0");

        rows[1].range_cell = suggestion("no-deps", "^1.1.0");
        rows[1].latest_cell = suggestion("no-deps", "^2.0.0");

        let mut model
            = model(rows);

        model.move_cursor(1, true);
        model.cycle_selection(-1);

        let changes: Vec<(String, String)> = model.changes().unwrap().into_iter()
            .map(|(declaration, range)| (declaration.file_path.to_file_string(), range.to_file_string()))
            .collect();

        assert_eq!(changes, vec![
            ("/project/package.json".to_string(), "^2.0.0".to_string()),
            ("/project/packages/a/package.json".to_string(), "^2.0.0".to_string()),
        ]);
    }
}
