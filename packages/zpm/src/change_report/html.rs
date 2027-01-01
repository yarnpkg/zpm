//! Renders a report as a page that stands on its own. The viewers it's
//! meant for (the pull request artifacts of GitHub, first of all) show it
//! in a sandbox that doesn't run scripts and doesn't load anything from
//! the network: the page ships its styles, and everything that reacts to
//! the reader is made of `<details>`, checkboxes, radio buttons, and
//! selectors.

use std::{collections::BTreeMap, fmt::Write};

use super::{
    diff::{FileDiff, FileStatus, LineKind, PackageDiff},
    packages::{ecosystem_label, Origin, PackageAddition, PackageChanges, PackageRemoval, PackageUpdate, UpdateKind},
    releases::{ReleaseChanges, ReleaseDecision, WorkspaceRelease},
    settings::SettingChange,
    sources::SourceChanges,
    ChangeReport,
};

const STYLESHEET: &str = include_str!("assets/report.css");
const LOGO: &str = include_str!("assets/logo.svg");

const WEBSITE_URL: &str = "https://v6.yarnpkg.com";

/// The icons of the buttons that end the rows; they take the color of the
/// text, and are hidden from screen readers (the buttons have a label).
const ICON_DIFF: &str = "<svg class=\"icon\" viewBox=\"0 0 16 16\" aria-hidden=\"true\"><path d=\"M8 2.5v6M5 5.5h6M5 12.5h6\"/></svg>";
const ICON_EXTERNAL: &str = "<svg class=\"icon\" viewBox=\"0 0 16 16\" aria-hidden=\"true\"><path d=\"M9.5 2.5h4v4M13.5 2.5 8 8M11.5 9.5v3a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3\"/></svg>";

/// How many rows a list shows before folding the others away.
const MAX_VISIBLE_ROWS: usize = 120;

/// How many workspaces get controls to pick another release strategy; each
/// of them comes with its own style rules.
const MAX_RELEASE_CONTROLS: usize = 200;

/// The strategies a reader can pick for a workspace, as `yarn version`
/// names them.
const RELEASE_OPTIONS: [&str; 4] = ["decline", "patch", "minor", "major"];

/// Everything on the page that isn't markup of ours goes through here:
/// package names, descriptions, and the files of the packages are all
/// written by strangers.
fn escape(text: &str) -> String {
    let mut escaped
        = String::with_capacity(text.len());

    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }

    escaped
}

/// A link that leaves the page; none for the urls that wouldn't lead to a
/// website (a `javascript:` tarball url is still a url).
fn external_link(url: &str, class: &str, content: &str) -> Option<String> {
    let is_web_url
        = url.starts_with("https://") || url.starts_with("http://");

    is_web_url.then(|| {
        format!("<a class=\"{}\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a>", class, escape(url), content)
    })
}

fn format_number(value: u64) -> String {
    let digits
        = value.to_string();

    let mut formatted
        = String::with_capacity(digits.len() + digits.len() / 3);

    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            formatted.push(',');
        }

        formatted.push(digit);
    }

    formatted
}

fn format_compact(value: u64) -> String {
    let scaled = |divisor: f64, suffix: &str| {
        let scaled
            = value as f64 / divisor;

        match scaled >= 100.0 {
            true => format!("{:.0}{}", scaled, suffix),
            false => format!("{:.1}{}", scaled, suffix),
        }
    };

    match value {
        1_000_000_000.. => scaled(1_000_000_000.0, "B"),
        1_000_000.. => scaled(1_000_000.0, "M"),
        1_000.. => scaled(1_000.0, "k"),
        _ => value.to_string(),
    }
}

fn plural(count: usize, singular: &str, plural: &str) -> String {
    match count {
        1 => format!("1 {}", singular),
        _ => format!("{} {}", format_number(count as u64), plural),
    }
}

fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn stat(additions: usize, deletions: usize) -> String {
    format!(
        "<span class=\"stat\"><span class=\"add\">+{}</span><span class=\"del\">−{}</span></span>",
        format_number(additions as u64),
        format_number(deletions as u64),
    )
}

fn render_commit(html: &mut String, report: &ChangeReport, label: &str, sha: &str) {
    let code
        = format!("<code>{}</code>", escape(short_sha(sha)));

    let link = report.project.repository_url.as_ref()
        .and_then(|repository_url| external_link(&format!("{}/commit/{}", repository_url, sha), "", &code));

    let _ = write!(html, "<span>{}</span>{}", label, link.unwrap_or(code));
}

fn render_header(html: &mut String, report: &ChangeReport) {
    let project
        = &report.project;

    html.push_str("<header class=\"bar\">");
    let _ = write!(html, "<div class=\"brand\">{}<span class=\"brand-name\">yarn</span></div>", LOGO.trim());

    let title = match (&project.repository, project.pull_request) {
        (Some(repository), Some(number)) => {
            let label
                = format!("{} <span class=\"dim\">#{}</span>", escape(repository), number);

            project.repository_url.as_ref()
                .and_then(|repository_url| external_link(&format!("{}/pull/{}", repository_url, number), "", &label))
                .unwrap_or(label)
        },

        (Some(repository), None) => escape(repository),
        (None, _) => escape(&project.name),
    };

    let _ = write!(html, "<span class=\"bar-title\">{}</span>", title);

    html.push_str("<span class=\"range\">");
    render_commit(html, report, "base", &project.base);

    if let Some(head) = &project.head {
        html.push_str("<span class=\"sep\">→</span>");
        render_commit(html, report, "head", head);
    }

    if project.uncommitted {
        html.push_str("<span>+ uncommitted changes</span>");
    }

    let _ = write!(html, "<span class=\"sep\">·</span><span>{}</span>", escape(&project.generated_at));
    html.push_str("</span></header>\n");
}

fn render_notes(html: &mut String, report: &ChangeReport) {
    for note in &report.notes {
        let _ = write!(html, "<p class=\"note\"><b>Heads up</b> — {}</p>\n", escape(note));
    }
}

fn render_package_name(html: &mut String, name: &str, url: Option<&str>) {
    let name
        = escape(name);

    let link
        = url.and_then(|url| external_link(url, "pkg-name", &name));

    match link {
        Some(link) => html.push_str(&link),
        None => { let _ = write!(html, "<span class=\"pkg-name\">{}</span>", name); },
    }
}

fn render_file(html: &mut String, file: &FileDiff) {
    let (letter, status) = match file.status {
        FileStatus::Added => ("A", "added"),
        FileStatus::Removed => ("D", "removed"),
        FileStatus::Modified => ("M", "modified"),
    };

    html.push_str("<details class=\"file\" open><summary>");

    let _ = write!(
        html,
        "<span class=\"file-status\" data-status=\"{}\" title=\"{}\">{}</span><span class=\"file-path\">{}</span>",
        status, status, letter, escape(&file.path),
    );

    if !file.binary {
        html.push_str(&stat(file.additions, file.deletions));
    }

    html.push_str("</summary>");

    if file.binary {
        html.push_str("<div class=\"file-note\">Binary file</div></details>\n");
        return;
    }

    if file.hunks.is_empty() {
        html.push_str("<div class=\"file-note\">Empty file</div></details>\n");
        return;
    }

    html.push_str("<div class=\"lines\"><div class=\"lines-inner\">");

    for hunk in &file.hunks {
        let _ = write!(
            html,
            "<div class=\"hunk\">@@ -{},{} +{},{} @@</div>",
            hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines,
        );

        for line in &hunk.lines {
            let class = match line.kind {
                LineKind::Context => "l",
                LineKind::Add => "l a",
                LineKind::Remove => "l d",
            };

            let number = |number: Option<usize>| {
                number.map(|number| number.to_string()).unwrap_or_default()
            };

            let _ = write!(
                html,
                "<div class=\"{}\"><i>{}</i><i>{}</i><code>{}</code></div>",
                class, number(line.old_line), number(line.new_line), escape(&line.text),
            );
        }
    }

    html.push_str("</div></div></details>\n");
}

fn render_diff(html: &mut String, package_diff: &PackageDiff, files: &[FileDiff], compare_url: Option<&str>) {
    html.push_str("<div class=\"diff\"><div class=\"diff-bar\">");

    let _ = write!(
        html,
        "<span>{} changed</span>{}",
        plural(package_diff.files_changed, "file", "files"),
        stat(package_diff.additions, package_diff.deletions),
    );

    if let Some(link) = compare_url.and_then(|url| external_link(url, "", "Full comparison ↗")) {
        html.push_str(&link);
    }

    html.push_str("</div>\n");

    for file in files {
        render_file(html, file);
    }

    html.push_str("</div>");
}

/// Where `to` starts to differ from `from`, at the start of a component of
/// the version: what's before it is shown as it is, the rest is colored
/// after the kind of the update, the way `yarn upgrade-interactive` does.
fn changed_offset(from: &str, to: &str) -> usize {
    let from
        = from.as_bytes();

    let mut component_start
        = 0;

    for (index, byte) in to.bytes().enumerate() {
        // A version that only adds components to the previous one (a
        // prerelease of it, ...) only gets those colored
        if index == from.len() && matches!(byte, b'.' | b'-' | b'+') {
            return index + 1;
        }

        if from.get(index) != Some(&byte) {
            return component_start;
        }

        if matches!(byte, b'.' | b'-' | b'+') {
            component_start = index + 1;
        }
    }

    match from.len() > to.len() {
        true => component_start,
        false => to.len(),
    }
}

fn render_version_change(html: &mut String, from: &str, to: &str, kind: UpdateKind) {
    if kind == UpdateKind::Changed {
        let _ = write!(html, "<span class=\"ver\"><span class=\"to\">{}</span></span>", escape(to));
        return;
    }

    let (same, changed)
        = to.split_at(changed_offset(from, to));

    let _ = write!(
        html,
        "<span class=\"ver\"><span class=\"from\">{}</span><span class=\"arrow\">→</span><span class=\"to\">{}<span class=\"chg\" data-kind=\"{}\">{}</span></span></span>",
        escape(from),
        escape(same),
        kind.label(),
        escape(changed),
    );
}

/// What the button at the end of a row does.
enum RowAction<'a> {
    /// Unfolds the diff inlined below the row
    Toggle,

    Link {url: &'a str, title: &'static str},

    /// Nothing; the button is still there, so that the rows look the same,
    /// and tells why
    Disabled {reason: &'static str},
}

fn render_action(html: &mut String, action: RowAction<'_>) {
    let link = match &action {
        RowAction::Link {url, title} => {
            let content
                = ICON_EXTERNAL;

            let is_web_url
                = url.starts_with("https://") || url.starts_with("http://");

            is_web_url.then(|| format!(
                "<a class=\"act\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\" title=\"{}\" aria-label=\"{}\">{}</a>",
                escape(url), title, title, content,
            ))
        },

        _ => None,
    };

    match (action, link) {
        (_, Some(link)) => {
            html.push_str(&link);
        },

        (RowAction::Toggle, _) => {
            let _ = write!(html, "<span class=\"act\" title=\"Show the diff\" aria-label=\"Show the diff\">{}</span>", ICON_DIFF);
        },

        (RowAction::Link {..}, None) => {
            render_action(html, RowAction::Disabled {reason: "The link doesn't lead to a website"});
        },

        (RowAction::Disabled {reason}, _) => {
            let _ = write!(html, "<span class=\"act\" data-disabled title=\"{}\" aria-label=\"{}\">{}</span>", reason, reason, ICON_DIFF);
        },
    }
}

/// How a row is shown, depending on the list it's part of.
#[derive(Clone, Copy)]
struct RowOptions {
    /// Whether the workspaces the list is about depend on the package
    /// themselves
    direct: bool,

    /// Whether to say what kind of change it is, for the lists that mix them
    show_kind: bool,

    /// Whether the diff can be inlined below the row; the lists that show
    /// a package several times only link to it
    inline_diff: bool,
}

fn update_action<'a>(update: &'a PackageUpdate, options: RowOptions) -> RowAction<'a> {
    let inline_files
        = update.diff.as_ref().and_then(|package_diff| package_diff.files.as_ref());

    if inline_files.is_some() && options.inline_diff {
        return RowAction::Toggle;
    }

    if let Some(url) = &update.compare_url {
        return RowAction::Link {url, title: "Compare the two versions"};
    }

    let reason = match (&update.diff, inline_files) {
        (_, Some(_))
            => "Group the changes by package to read the diff",

        (Some(_), None)
            => "The diff is too large to be shown here",

        (None, _) if update.kind == UpdateKind::Changed
            => "Same version, fetched from somewhere else",

        (None, _) if update.origin != Origin::Npm
            => "Only the packages of the npm registry can be compared",

        (None, _)
            => "The versions couldn't be compared: the package is too large, or doesn't come from the public npm registry",
    };

    RowAction::Disabled {reason}
}

/// The second line of a row: the tags, then what the registry says of the
/// package.
fn render_row_details(html: &mut String, tags: &str, license: Option<&String>, previous_license: Option<&String>, author: Option<&String>, weekly_downloads: Option<u64>) {
    let _ = write!(html, "<span class=\"c-tags\">{}</span>", tags);

    html.push_str("<span class=\"c-license\">");

    match (previous_license, license) {
        (Some(previous_license), license) => {
            let _ = write!(
                html,
                "<span class=\"license\" data-changed title=\"The license changed\">⚠ {} → {}</span>",
                escape(previous_license),
                escape(license.map(|license| license.as_str()).unwrap_or("none")),
            );
        },

        (None, Some(license)) => {
            let _ = write!(html, "<span class=\"license\" title=\"License\">{}</span>", escape(license));
        },

        (None, None) => {},
    }

    html.push_str("</span><span class=\"c-meta\">");

    if let Some(author) = author {
        let _ = write!(html, "<span title=\"Author\">{}</span>", escape(author));
    }

    if let Some(weekly_downloads) = weekly_downloads {
        let _ = write!(
            html,
            "<span title=\"{} downloads last week\">↓ {} / week</span>",
            format_number(weekly_downloads),
            format_compact(weekly_downloads),
        );
    }

    html.push_str("</span>");
}

fn dependents_tag(dependents: &[String], direct: bool) -> String {
    match direct {
        true => format!("<span class=\"pill\" data-tone=\"accent\" title=\"A dependency of {}\">direct</span>", escape(&dependents.join(", "))),
        false => String::new(),
    }
}

fn deprecation_tag(deprecated: Option<&String>) -> String {
    match deprecated {
        Some(message) => format!("<span class=\"pill\" data-tone=\"danger\" title=\"{}\">deprecated</span>", escape(message)),
        None => String::new(),
    }
}

/// Every row is made of the same two lines, whose columns line up from one
/// row to the next: the package and what changed, then what's known of it.
fn render_update(html: &mut String, update: &PackageUpdate, options: RowOptions) {
    let action
        = update_action(update, options);

    let inline_files = match action {
        RowAction::Toggle => update.diff.as_ref().and_then(|package_diff| package_diff.files.as_deref()),
        _ => None,
    };

    // Only the rows that have something to unfold are made to be clicked
    let (row_tag, main_tag) = match inline_files {
        Some(_) => ("details", "summary"),
        None => ("div", "div"),
    };

    let direct = match options.direct {
        true => " data-direct",
        false => "",
    };

    let _ = write!(html, "<{} class=\"row\" data-kind=\"{}\"{}><{} class=\"row-main\">", row_tag, update.kind.label(), direct, main_tag);

    html.push_str("<span class=\"c-name\">");
    render_package_name(html, &update.name, update.url.as_deref());
    html.push_str("</span><span class=\"c-ver\">");
    render_version_change(html, &update.from.version, &update.to.version, update.kind);
    html.push_str("</span><span class=\"c-info\">");

    // What a version is fetched through only matters when it's not just
    // the version itself
    if update.origin != Origin::Npm || update.kind == UpdateKind::Changed {
        let _ = write!(html, "<span class=\"ref\" title=\"Was {}\">{}</span>", escape(&update.from.reference), escape(&update.to.reference));
    }

    html.push_str("</span><span class=\"c-stat\">");

    if let Some(package_diff) = &update.diff {
        html.push_str(&stat(package_diff.additions, package_diff.deletions));
    }

    html.push_str("</span>");
    render_action(html, action);

    let mut tags
        = String::new();

    if options.show_kind {
        let _ = write!(tags, "<span class=\"kind\" data-kind=\"{}\">{}</span>", update.kind.label(), update.kind.label());
    }

    tags.push_str(&dependents_tag(&update.dependents, options.direct));

    if update.from_kept && update.kind != UpdateKind::Changed {
        let _ = write!(
            tags,
            "<span class=\"pill\" title=\"Other packages still depend on {}, which stays installed\">{} kept</span>",
            escape(&update.from.version),
            escape(&update.from.version),
        );
    }

    tags.push_str(&deprecation_tag(update.info.as_ref().and_then(|info| info.deprecated.as_ref())));

    render_row_details(
        html,
        &tags,
        update.info.as_ref().and_then(|info| info.license.as_ref()),
        update.previous_license.as_ref(),
        update.info.as_ref().and_then(|info| info.author.as_ref()),
        update.info.as_ref().and_then(|info| info.weekly_downloads),
    );

    let _ = write!(html, "</{}>", main_tag);

    if let (Some(package_diff), Some(files)) = (&update.diff, inline_files) {
        render_diff(html, package_diff, files, update.compare_url.as_deref());
    }

    let _ = write!(html, "</{}>\n", row_tag);
}

fn render_addition(html: &mut String, addition: &PackageAddition, options: RowOptions) {
    let direct = match options.direct {
        true => " data-direct",
        false => "",
    };

    let _ = write!(html, "<div class=\"row\" data-kind=\"added\"{}><div class=\"row-main\">", direct);

    html.push_str("<span class=\"c-name\">");
    render_package_name(html, &addition.name, addition.url.as_deref());
    let _ = write!(html, "</span><span class=\"c-ver\"><span class=\"ver\"><span class=\"to\"><span class=\"chg\" data-kind=\"added\">{}</span></span></span></span>", escape(&addition.locked.version));

    html.push_str("<span class=\"c-info\">");

    match (&addition.origin, addition.info.as_ref().and_then(|info| info.description.as_ref())) {
        (Origin::Npm, Some(description)) => {
            let _ = write!(html, "<span class=\"desc\" title=\"{}\">{}</span>", escape(description), escape(description));
        },

        (Origin::Npm, None) => {},

        _ => {
            let _ = write!(html, "<span class=\"ref\">{}</span>", escape(&addition.locked.reference));
        },
    }

    html.push_str("</span><span class=\"c-stat\"></span>");

    match &addition.url {
        Some(url) => render_action(html, RowAction::Link {url, title: "Read about the package"}),
        None => render_action(html, RowAction::Disabled {reason: "No page to read about the package"}),
    }

    let mut tags
        = String::new();

    if options.show_kind {
        tags.push_str("<span class=\"kind\" data-kind=\"added\">added</span>");
    }

    tags.push_str(&dependents_tag(&addition.dependents, options.direct));
    tags.push_str(&deprecation_tag(addition.info.as_ref().and_then(|info| info.deprecated.as_ref())));

    render_row_details(
        html,
        &tags,
        addition.info.as_ref().and_then(|info| info.license.as_ref()),
        None,
        addition.info.as_ref().and_then(|info| info.author.as_ref()),
        addition.info.as_ref().and_then(|info| info.weekly_downloads),
    );

    html.push_str("</div></div>\n");
}

/// Renders the rows of a list, folding the ones past the first screens.
fn render_rows<T>(html: &mut String, items: &[T], noun: &str, render_item: impl Fn(&mut String, &T)) {
    let (visible, folded)
        = items.split_at(items.len().min(MAX_VISIBLE_ROWS));

    for item in visible {
        render_item(html, item);
    }

    if folded.is_empty() {
        return;
    }

    let _ = write!(html, "<details class=\"more\"><summary>Show the {} other {}</summary>\n", format_number(folded.len() as u64), noun);

    for item in folded {
        render_item(html, item);
    }

    html.push_str("</details>\n");
}

/// The sections the updates are split into, by how much attention they
/// deserve.
const UPDATE_SECTIONS: [(&str, &str, &[UpdateKind]); 5] = [
    ("downgrades", "Downgrades", &[UpdateKind::Downgrade]),
    ("major", "Major upgrades", &[UpdateKind::Major]),
    ("minor", "Minor upgrades", &[UpdateKind::Minor]),
    ("patch", "Patch upgrades", &[UpdateKind::Patch]),
    ("other", "Other updates", &[UpdateKind::Prerelease, UpdateKind::Changed]),
];

fn render_section_head(html: &mut String, id: &str, title: &str, count: usize, kind: &str) {
    let _ = write!(
        html,
        "<section class=\"card\" id=\"{}\">\n<header class=\"card-head\"><h2>{}<span class=\"count\" data-kind=\"{}\">{}</span></h2></header>\n<div class=\"rows\">\n",
        id, title, kind, format_number(count as u64),
    );
}

fn render_additions(html: &mut String, additions: &[PackageAddition]) {
    if additions.is_empty() {
        return;
    }

    render_section_head(html, "added", "Added packages", additions.len(), "added");

    render_rows(html, additions, "packages", |html, addition| {
        render_addition(html, addition, RowOptions {
            direct: !addition.dependents.is_empty(),
            show_kind: false,
            inline_diff: true,
        });
    });

    html.push_str("</div>\n</section>\n");
}

fn render_update_sections(html: &mut String, updates: &[PackageUpdate]) {
    for (id, title, kinds) in UPDATE_SECTIONS {
        let section_updates = updates.iter()
            .filter(|update| kinds.contains(&update.kind))
            .collect::<Vec<_>>();

        if section_updates.is_empty() {
            continue;
        }

        render_section_head(html, id, title, section_updates.len(), kinds[0].label());

        render_rows(html, &section_updates, "updates", |html, update| {
            render_update(html, update, RowOptions {
                direct: !update.dependents.is_empty(),
                show_kind: kinds.len() > 1,
                inline_diff: true,
            });
        });

        html.push_str("</div>\n</section>\n");
    }
}

/// A value of a setting, as the configuration file would write it.
fn render_setting_value(html: &mut String, value: Option<&str>) {
    let Some(value) = value else {
        html.push_str("<span class=\"unset\" title=\"The project doesn't set it\">unset</span>");
        return;
    };

    // Strings are shown without their quotes, like in the file
    let value = serde_json::from_str::<String>(value)
        .unwrap_or_else(|_| value.to_string());

    let _ = write!(html, "<code>{}</code>", escape(&value));
}

fn render_settings(html: &mut String, settings: &[SettingChange]) {
    if settings.is_empty() {
        return;
    }

    html.push_str("<section class=\"card\" id=\"settings\">\n");
    let _ = write!(html, "<header class=\"card-head\"><h2>Configuration<span class=\"count\" data-tone=\"warning\">{}</span></h2></header>\n", settings.len());
    html.push_str("<p class=\"card-lead\">Settings the branch changes in the configuration of the project. Secrets are redacted.</p>\n<div class=\"settings\">\n");

    for setting in settings {
        let _ = write!(html, "<div class=\"setting\"><code class=\"setting-name\">{}</code><span class=\"setting-change\">", escape(&setting.name));
        render_setting_value(html, setting.from.as_deref());
        html.push_str("<span class=\"arrow\">→</span>");
        render_setting_value(html, setting.to.as_deref());
        html.push_str("</span></div>\n");
    }

    html.push_str("</div>\n</section>\n");
}

fn render_removal(html: &mut String, removal: &PackageRemoval) {
    let _ = write!(html, "<span class=\"tag\">{}<span class=\"tag-version\">@{}</span>", escape(&removal.name), escape(&removal.version));

    if let Some(ecosystem) = ecosystem_label(removal.ecosystem) {
        let _ = write!(html, "<small>{}</small>", ecosystem);
    }

    if removal.others_remain {
        html.push_str("<small title=\"Other versions of the package are still installed\">others remain</small>");
    }

    html.push_str("</span>");
}

fn render_removals(html: &mut String, removals: &[PackageRemoval]) {
    if removals.is_empty() {
        return;
    }

    html.push_str("<section class=\"card\" id=\"removed\">\n");
    let _ = write!(html, "<header class=\"card-head\"><h2>Removed packages<span class=\"count\">{}</span></h2></header>\n", format_number(removals.len() as u64));
    html.push_str("<div class=\"tags\">");

    for removal in removals {
        render_removal(html, removal);
    }

    html.push_str("</div>\n</section>\n");
}

fn render_sources(html: &mut String, sources: &SourceChanges) {
    // The sources the base already used are only worth listing next to
    // new ones
    if sources.added.is_empty() {
        return;
    }

    html.push_str("<section class=\"card\" id=\"sources\">\n");

    match sources.added.is_empty() {
        true => {
            html.push_str("<header class=\"card-head\"><h2>New sources<span class=\"count\">0</span></h2></header>\n");
            html.push_str("<p class=\"empty\">Every package is downloaded from somewhere the base already downloaded packages from.</p>\n");
        },

        false => {
            let _ = write!(html, "<header class=\"card-head\"><h2>New sources<span class=\"count\" data-tone=\"warning\">{}</span></h2></header>\n", sources.added.len());
            html.push_str("<p class=\"card-lead\">Places this branch downloads code from that the base didn't. Whoever controls them controls what gets installed.</p>\n");

            for source in &sources.added {
                let packages = source.packages.iter()
                    .map(|package| format!("<code>{}</code>", escape(package)))
                    .collect::<Vec<_>>()
                    .join(", ");

                let others = match source.package_count.saturating_sub(source.packages.len()) {
                    0 => String::new(),
                    count => format!(", and {} more", format_number(count as u64)),
                };

                let _ = write!(
                    html,
                    "<div class=\"source\"><span class=\"source-kind\">{}</span><code class=\"source-location\">{}</code><span class=\"source-packages\">Serves {}: {}{}</span></div>\n",
                    source.source.kind.label(),
                    escape(&source.source.location),
                    plural(source.package_count, "package", "packages"),
                    packages,
                    others,
                );
            }
        },
    }

    if !sources.known.is_empty() {
        let _ = write!(html, "<details class=\"known\"><summary>{} the base already used</summary><ul>", plural(sources.known.len(), "source", "sources"));

        for source in &sources.known {
            let _ = write!(html, "<li><span>{}</span><code>{}</code></li>", source.kind.label(), escape(&source.location));
        }

        html.push_str("</ul></details>\n");
    }

    html.push_str("</section>\n");
}

fn decision_label(decision: ReleaseDecision) -> &'static str {
    match decision {
        ReleaseDecision::Release => "release",
        ReleaseDecision::Bumped => "bumped",
        ReleaseDecision::Undecided => "undecided",
        ReleaseDecision::Declined => "declined",
    }
}

/// The strategy a reader would have to pick to get what the branch
/// already recorded for a workspace, if it's one they can pick.
fn recorded_option(release: &WorkspaceRelease) -> Option<&'static str> {
    match release.decision {
        ReleaseDecision::Declined
            => Some("decline"),

        ReleaseDecision::Release
            => RELEASE_OPTIONS.iter().copied().find(|option| release.strategy.as_deref() == Some(*option)),

        _
            => None,
    }
}

struct ReleasePlan {
    /// One line per strategy that can be picked, shown once it is
    commands: String,

    /// The selectors of those lines, each for when its strategy is picked
    selectors: Vec<String>,
}

fn render_release(html: &mut String, plan: &mut ReleasePlan, index: usize, release: &WorkspaceRelease, with_controls: bool) {
    let decision
        = decision_label(release.decision);

    let _ = write!(html, "<div class=\"release\"><span class=\"decision\" data-decision=\"{}\">{}</span>", decision, decision);

    let _ = write!(
        html,
        "<span class=\"pkg\"><span class=\"pkg-name\">{}</span><span class=\"path\">{}</span></span>",
        escape(&release.name),
        escape(&release.path),
    );

    let from_version = match release.decision {
        ReleaseDecision::Bumped => release.previous_version.as_deref(),
        _ => release.current_version.as_deref(),
    };

    match (from_version, release.next_version.as_deref()) {
        (Some(from), Some(to)) => {
            let _ = write!(
                html,
                "<span class=\"ver\"><span class=\"from\">{}</span><span class=\"arrow\">→</span><span class=\"to\">{}</span></span>",
                escape(from),
                escape(to),
            );
        },

        (Some(version), None) | (None, Some(version)) => {
            let _ = write!(html, "<span class=\"ver\"><span class=\"from\">{}</span></span>", escape(version));
        },

        (None, None) => {
            html.push_str("<span class=\"ver\"></span>");
        },
    }

    // The version of a workspace the branch bumped itself isn't something
    // `yarn version` records
    let is_adjustable
        = with_controls && release.decision != ReleaseDecision::Bumped;

    if !is_adjustable {
        let explanation = match release.decision {
            ReleaseDecision::Bumped => "set in the manifest",
            _ => "",
        };

        let _ = write!(html, "<span class=\"release-fixed\">{}</span></div>\n", explanation);
        return;
    }

    // A workspace that has no version can't be bumped, only declined
    let options: &[&str] = match release.current_version {
        Some(_) => &RELEASE_OPTIONS,
        None => &RELEASE_OPTIONS[..1],
    };

    let recorded
        = recorded_option(release);

    let _ = write!(html, "<fieldset class=\"seg\" aria-label=\"Release strategy of {}\">", escape(&release.name));

    // What's recorded can't always be picked again (an exact version, say),
    // so it gets an option of its own for the reader to come back to
    if recorded.is_none() {
        let label = match release.strategy.as_deref() {
            Some(strategy) => escape(strategy),
            None => "undecided".to_string(),
        };

        let _ = write!(html, "<input type=\"radio\" name=\"r{index}\" id=\"r{index}-keep\" checked data-recorded><label for=\"r{index}-keep\">{label}</label>");
    }

    for option in options.iter().copied() {
        let id
            = format!("r{}-{}", index, option);

        let state = match recorded == Some(option) {
            true => " checked data-recorded",
            false => "",
        };

        let _ = write!(html, "<input type=\"radio\" name=\"r{index}\" id=\"{id}\"{state}><label for=\"{id}\">{option}</label>");

        if recorded != Some(option) {
            let _ = write!(plan.commands, "<code data-for=\"{}\">yarn workspace {} version {} --deferred</code>", id, escape(&release.name), option);
            plan.selectors.push(format!(".card:has(#{}:checked) [data-for=\"{}\"]", id, id));
        }
    }

    html.push_str("</fieldset></div>\n");
}

/// Renders the releases, and returns the style rules that go with them.
fn render_releases(html: &mut String, releases: &ReleaseChanges) -> String {
    if releases.workspaces.is_empty() {
        return String::new();
    }

    html.push_str("<section class=\"card\" id=\"releases\">\n");
    let _ = write!(html, "<header class=\"card-head\"><h2>Releases<span class=\"count\">{}</span></h2></header>\n", releases.workspaces.len());

    let mut plan = ReleasePlan {
        commands: String::new(),
        selectors: Vec::new(),
    };

    let with_controls
        = releases.workspaces.len() <= MAX_RELEASE_CONTROLS;

    for (index, release) in releases.workspaces.iter().enumerate() {
        render_release(html, &mut plan, index, release, with_controls);
    }

    if !plan.selectors.is_empty() {
        html.push_str("<div class=\"plan\"><p class=\"plan-title\">Changing these decisions</p>");
        html.push_str("<p class=\"plan-hint\" data-when=\"idle\">This page can't change the branch itself. Pick other strategies above, and it lists the commands that record them.</p>");
        let _ = write!(html, "<pre class=\"plan-commands\">{}</pre>", plan.commands);
        html.push_str("<p class=\"plan-hint\" data-when=\"picked\">Run them from the project, then commit what they changed in <code>.yarn/versions</code>.</p></div>\n");
    }

    html.push_str("</section>\n");

    match plan.selectors.is_empty() {
        true => String::new(),
        false => format!("{} {{ display: block; }}\n", plan.selectors.join(",\n")),
    }
}

/// A change of the packages, as one of the workspaces it reaches sees it.
#[derive(Clone, Copy)]
enum WorkspaceChange<'a> {
    Update(&'a PackageUpdate),
    Addition(&'a PackageAddition),
}

#[derive(Default)]
struct WorkspaceImpact<'a> {
    /// The changes of the packages the workspace depends on itself
    direct: Vec<WorkspaceChange<'a>>,

    /// The changes that come through other packages
    transitive: Vec<WorkspaceChange<'a>>,
}

/// The changes each workspace gets, by workspace name: the added packages
/// first, then the updates in the order of their sections.
fn group_by_workspace(packages: &PackageChanges) -> BTreeMap<&str, WorkspaceImpact<'_>> {
    let mut impacts: BTreeMap<&str, WorkspaceImpact<'_>>
        = BTreeMap::new();

    let updates = UPDATE_SECTIONS.iter()
        .flat_map(|(_, _, kinds)| packages.updated.iter().filter(|update| kinds.contains(&update.kind)));

    let changes = packages.added.iter()
        .map(|addition| (WorkspaceChange::Addition(addition), &addition.dependents, &addition.workspaces))
        .chain(updates.map(|update| (WorkspaceChange::Update(update), &update.dependents, &update.workspaces)));

    for (change, dependents, workspaces) in changes {
        for workspace in workspaces {
            let impact
                = impacts.entry(workspace.as_str()).or_default();

            match dependents.contains(workspace) {
                true => impact.direct.push(change),
                false => impact.transitive.push(change),
            }
        }
    }

    impacts
}

fn render_workspace_change(html: &mut String, change: &WorkspaceChange<'_>, direct: bool) {
    let options = RowOptions {
        direct,
        show_kind: true,
        inline_diff: false,
    };

    match change {
        WorkspaceChange::Update(update) => render_update(html, update, options),
        WorkspaceChange::Addition(addition) => render_addition(html, addition, options),
    }
}

fn render_workspace_impact(html: &mut String, name: &str, impact: &WorkspaceImpact<'_>, release: Option<&WorkspaceRelease>) {
    html.push_str("<section class=\"card\">\n");
    let _ = write!(html, "<header class=\"card-head\"><h2 class=\"ws-name\">{}<span class=\"count\">{}</span></h2>", escape(name), format_number((impact.direct.len() + impact.transitive.len()) as u64));

    html.push_str("<div class=\"chips\">");

    if !impact.direct.is_empty() {
        let _ = write!(html, "<span class=\"pill\" data-tone=\"accent\" title=\"Changes of the packages the workspace depends on itself\">{} direct</span>", impact.direct.len());
    }

    if !impact.transitive.is_empty() {
        let _ = write!(html, "<span class=\"pill\" title=\"Changes that come through other packages\">{} transitive</span>", impact.transitive.len());
    }

    if let Some(release) = release {
        let tone = match release.decision {
            ReleaseDecision::Undecided => " data-tone=\"warning\"",
            _ => "",
        };

        let _ = write!(html, "<a class=\"pill\"{} href=\"#releases\">{}</a>", tone, decision_label(release.decision));
    }

    html.push_str("</div></header>\n<div class=\"rows\">\n");

    render_rows(html, &impact.direct, "changes", |html, change| render_workspace_change(html, change, true));

    if !impact.transitive.is_empty() {
        match impact.direct.is_empty() {
            true => {
                render_rows(html, &impact.transitive, "changes", |html, change| render_workspace_change(html, change, false));
            },

            false => {
                let _ = write!(html, "<details class=\"more\"><summary>Show the {} changes that come through other packages</summary>\n", format_number(impact.transitive.len() as u64));

                for change in &impact.transitive {
                    render_workspace_change(html, change, false);
                }

                html.push_str("</details>\n");
            },
        }
    }

    html.push_str("</div>\n</section>\n");
}

/// Renders the package changes, one section per kind of change, along with
/// a toolbar that can show them grouped by the workspaces they reach
/// instead, or only show the packages the workspaces depend on themselves.
/// The toolbar is made of inputs that come before everything they act on,
/// which the stylesheet reads with sibling selectors; nothing runs on the
/// page.
fn render_package_views(html: &mut String, report: &ChangeReport) {
    let packages
        = &report.packages;

    if packages.updated.is_empty() && packages.added.is_empty() {
        return;
    }

    let impacts
        = group_by_workspace(packages);

    // With a single workspace there's nothing to group
    let has_workspace_view
        = impacts.len() >= 2;

    let total_count
        = packages.updated.len() + packages.added.len();

    let direct_count
        = packages.updated.iter().filter(|update| !update.dependents.is_empty()).count()
            + packages.added.iter().filter(|addition| !addition.dependents.is_empty()).count();

    let has_direct_filter
        = direct_count > 0 && direct_count < total_count;

    if has_workspace_view {
        html.push_str("<input class=\"f\" type=\"radio\" name=\"view\" id=\"view-packages\" checked>");
        html.push_str("<input class=\"f\" type=\"radio\" name=\"view\" id=\"view-workspaces\">");
    }

    if has_direct_filter {
        html.push_str("<input class=\"f\" type=\"checkbox\" id=\"f-direct\">");
    }

    if has_workspace_view || has_direct_filter {
        html.push_str("\n<div class=\"toolbar\">");

        if has_workspace_view {
            let _ = write!(
                html,
                "<span class=\"toolbar-label\">Group by</span><span class=\"chips\"><label class=\"chip\" for=\"view-packages\">package</label><label class=\"chip\" for=\"view-workspaces\">workspace<b>{}</b></label></span>",
                impacts.len(),
            );
        }

        if has_direct_filter {
            let _ = write!(html, "<span class=\"chips\"><label class=\"chip\" for=\"f-direct\" title=\"Only show the packages that workspaces depend on themselves\">direct only<b>{}</b></label></span>", direct_count);
        }

        html.push_str("</div>\n");
    }

    if has_workspace_view {
        html.push_str("<div class=\"view\" data-view=\"packages\">\n");
    }

    render_additions(html, &packages.added);
    render_update_sections(html, &packages.updated);

    if !has_workspace_view {
        return;
    }

    html.push_str("</div>\n<div class=\"view\" data-view=\"workspaces\">\n");

    for (name, impact) in &impacts {
        let release = report.releases.workspaces.iter()
            .find(|release| release.name == *name);

        render_workspace_impact(html, name, impact, release);
    }

    html.push_str("</div>\n");
}

fn render_footer(html: &mut String) {
    let _ = write!(
        html,
        "<footer class=\"foot\"><span>Generated by <code>yarn info --report</code> · Yarn {}</span><a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">v6.yarnpkg.com</a></footer>\n",
        escape(&zpm_switch::get_bin_version()),
        WEBSITE_URL,
    );
}

pub fn render(report: &ChangeReport) -> String {
    let mut body
        = String::new();

    render_header(&mut body, report);
    render_notes(&mut body, report);

    if report.is_empty() {
        body.push_str("<section class=\"card\"><p class=\"empty\">This branch doesn't change the packages the project installs, nor its configuration, and doesn't release any workspace.</p></section>\n");
    }

    // The changes that deserve the most attention come first
    render_settings(&mut body, &report.settings);
    render_sources(&mut body, &report.sources);
    render_package_views(&mut body, report);
    render_removals(&mut body, &report.packages.removed);

    let release_rules
        = render_releases(&mut body, &report.releases);

    render_footer(&mut body);

    let title = match (&report.project.repository, report.project.pull_request) {
        (Some(repository), Some(number)) => format!("Yarn report · {}#{}", repository, number),
        (Some(repository), None) => format!("Yarn report · {}", repository),
        (None, _) => format!("Yarn report · {}", report.project.name),
    };

    let mut html
        = String::with_capacity(STYLESHEET.len() + body.len() + 1024);

    html.push_str("<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    html.push_str("<meta name=\"color-scheme\" content=\"dark light\">\n");
    let _ = write!(html, "<title>{}</title>\n", escape(&title));
    html.push_str("<style>\n");
    html.push_str(STYLESHEET);
    html.push_str(&release_rules);
    html.push_str("</style>\n</head>\n<body>\n<main class=\"page\">\n");
    html.push_str(&body);
    html.push_str("</main>\n</body>\n</html>\n");

    html
}

#[cfg(test)]
mod tests {
    use zpm_primitives::{EcosystemName, Locator};
    use zpm_utils::FromFileString;

    use crate::change_report::{
        diff::{DiffHunk, DiffLine},
        metadata::PackageInfo,
        packages::{LockedVersion, PackageChanges},
        sources::{NewSource, Source, SourceKind},
        ReportProject,
    };

    use super::*;

    fn locked(locator: &str, version: &str) -> LockedVersion {
        LockedVersion {
            version: version.to_string(),
            reference: format!("npm:{}", version),
            locator: Locator::from_file_string(locator).unwrap(),
        }
    }

    fn report() -> ChangeReport {
        ChangeReport {
            project: ReportProject {
                name: "my-project".to_string(),
                base: "0123456789abcdef".to_string(),
                head: Some("fedcba9876543210".to_string()),
                repository: Some("yarnpkg/zpm".to_string()),
                repository_url: Some("https://github.com/yarnpkg/zpm".to_string()),
                pull_request: Some(42),
                uncommitted: false,
                generated_at: "2026-01-01 00:00 UTC".to_string(),
            },
            packages: PackageChanges::default(),
            settings: Vec::new(),
            sources: SourceChanges::default(),
            releases: ReleaseChanges {
                workspaces: Vec::new(),
                versioning_files: Vec::new(),
            },
            notes: Vec::new(),
        }
    }

    fn update() -> PackageUpdate {
        PackageUpdate {
            name: "left-pad".to_string(),
            ecosystem: EcosystemName::Npm,
            origin: Origin::Npm,
            kind: UpdateKind::Major,
            from: locked("left-pad@npm:1.0.0", "1.0.0"),
            to: locked("left-pad@npm:2.0.0", "2.0.0"),
            from_kept: false,
            dependents: vec!["my-project".to_string()],
            workspaces: vec!["my-project".to_string()],
            info: Some(PackageInfo {
                description: None,
                license: Some("MIT".to_string()),
                author: Some("<b>someone</b>".to_string()),
                weekly_downloads: Some(1_234_567),
                deprecated: None,
                unpacked_size: Some(1024),
            }),
            previous_license: Some("WTFPL".to_string()),
            diff: None,
            url: Some("https://v6.yarnpkg.com/package/left-pad/2.0.0".to_string()),
            compare_url: Some("https://v6.yarnpkg.com/package/left-pad/2.0.0..1.0.0/compare".to_string()),
        }
    }

    #[test]
    fn it_should_format_numbers() {
        assert_eq!(format_number(0), "0");
        assert_eq!(format_number(999), "999");
        assert_eq!(format_number(1_000), "1,000");
        assert_eq!(format_number(98_234_112), "98,234,112");

        assert_eq!(format_compact(950), "950");
        assert_eq!(format_compact(12_340), "12.3k");
        assert_eq!(format_compact(98_234_112), "98.2M");
        assert_eq!(format_compact(312_000_000), "312M");
        assert_eq!(format_compact(2_500_000_000), "2.5B");
    }

    #[test]
    fn it_should_only_offer_to_group_by_workspace_when_there_are_several() {
        let mut report
            = report();

        report.packages.updated.push(update());

        let html
            = render(&report);

        assert!(html.contains("id=\"major\""));
        assert!(!html.contains("id=\"view-workspaces\""));
    }

    #[test]
    fn it_should_color_the_part_of_the_version_that_changed() {
        assert_eq!(changed_offset("1.168.22", "1.170.46"), 2);
        assert_eq!(changed_offset("4.1.14", "4.3.5"), 2);
        assert_eq!(changed_offset("18.3.1", "19.3.1"), 0);
        assert_eq!(changed_offset("1.0.0", "1.0.1"), 4);
        assert_eq!(changed_offset("1.0.0-rc.1", "1.0.0-rc.2"), 9);
        assert_eq!(changed_offset("1.0.0-rc.1", "1.0.0"), 4);
        assert_eq!(changed_offset("1.0.0", "1.0.0-rc.1"), 6);
        assert_eq!(changed_offset("1.0.0", "1.0.0"), 5);

        let mut html
            = String::new();

        render_version_change(&mut html, "4.1.14", "4.3.5", UpdateKind::Minor);

        assert_eq!(html, "<span class=\"ver\"><span class=\"from\">4.1.14</span><span class=\"arrow\">→</span><span class=\"to\">4.<span class=\"chg\" data-kind=\"minor\">3.5</span></span></span>");
    }

    #[test]
    fn it_should_list_the_most_critical_changes_first() {
        let mut report
            = report();

        report.settings.push(SettingChange {
            name: "npmRegistryServer".to_string(),
            from: None,
            to: Some("\"https://registry.example.org\"".to_string()),
        });

        report.sources.added.push(NewSource {
            source: Source {kind: SourceKind::NpmRegistry, location: "https://registry.example.org".to_string()},
            packages: vec!["left-pad@2.0.0".to_string()],
            package_count: 1,
        });

        let mut patch
            = update();

        patch.name = "is-even".to_string();
        patch.kind = UpdateKind::Patch;

        report.packages.updated.push(update());
        report.packages.updated.push(patch);

        report.packages.added.push(PackageAddition {
            name: "is-odd".to_string(),
            ecosystem: EcosystemName::Npm,
            origin: Origin::Npm,
            locked: locked("is-odd@npm:3.0.1", "3.0.1"),
            dependents: Vec::new(),
            workspaces: vec!["my-project".to_string()],
            info: None,
            url: None,
        });

        report.packages.removed.push(PackageRemoval {
            name: "is-number".to_string(),
            ecosystem: EcosystemName::Npm,
            origin: Origin::Npm,
            version: "1.0.0".to_string(),
            others_remain: false,
        });

        let html
            = render(&report);

        let positions = ["id=\"settings\"", "id=\"sources\"", "id=\"added\"", "id=\"major\"", "id=\"patch\"", "id=\"removed\""].iter()
            .map(|id| html.find(id).unwrap_or_else(|| panic!("Expected {} in the page", id)))
            .collect::<Vec<_>>();

        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "{:?}", positions);

        // Strings are shown as the configuration file writes them
        assert!(html.contains("<code class=\"setting-name\">npmRegistryServer</code><span class=\"setting-change\"><span class=\"unset\""));
        assert!(html.contains("<code>https://registry.example.org</code></span></div>"));
    }

    #[test]
    fn it_should_always_end_the_rows_with_a_button() {
        let mut report
            = report();

        let mut update
            = update();

        update.compare_url = None;
        report.packages.updated.push(update);

        let html
            = render(&report);

        assert!(html.contains("<span class=\"act\" data-disabled title=\"The versions couldn't be compared"));
    }

    #[test]
    fn it_should_group_the_changes_by_workspace() {
        let mut report
            = report();

        // A direct dependency of the root workspace, which reaches a
        // second workspace through it
        let mut update
            = update();

        update.workspaces = vec!["my-project".to_string(), "other-workspace".to_string()];
        report.packages.updated.push(update);

        report.packages.added.push(PackageAddition {
            name: "is-odd".to_string(),
            ecosystem: EcosystemName::Npm,
            origin: Origin::Npm,
            locked: locked("is-odd@npm:3.0.1", "3.0.1"),
            dependents: Vec::new(),
            workspaces: vec!["other-workspace".to_string()],
            info: None,
            url: None,
        });

        let impacts
            = group_by_workspace(&report.packages);

        assert_eq!(impacts.keys().copied().collect::<Vec<_>>(), vec!["my-project", "other-workspace"]);
        assert_eq!((impacts["my-project"].direct.len(), impacts["my-project"].transitive.len()), (1, 0));
        assert_eq!((impacts["other-workspace"].direct.len(), impacts["other-workspace"].transitive.len()), (0, 2));

        let html
            = render(&report);

        // Both views are there, the package one first; the radio inputs
        // that pick one come before both, as sibling selectors require
        let packages_input
            = html.find("<input class=\"f\" type=\"radio\" name=\"view\" id=\"view-packages\" checked>").unwrap();
        let workspaces_input
            = html.find("id=\"view-workspaces\"").unwrap();
        let packages_view
            = html.find("<div class=\"view\" data-view=\"packages\">").unwrap();
        let workspaces_view
            = html.find("<div class=\"view\" data-view=\"workspaces\">").unwrap();

        assert!(packages_input < workspaces_input);
        assert!(workspaces_input < packages_view);
        assert!(packages_view < workspaces_view);

        assert!(html.contains("#view-workspaces:checked ~ .view[data-view=\"packages\"]"));
        assert!(html.contains("<h2 class=\"ws-name\">other-workspace<span class=\"count\">2</span></h2>"));
        assert!(html.contains("<span class=\"kind\" data-kind=\"added\">added</span>"));

        // Still nothing that the viewers of pull request artifacts would
        // refuse to run
        assert!(!html.to_lowercase().contains("<script"));
    }

    #[test]
    fn it_should_say_when_there_is_nothing_to_report() {
        let html
            = render(&report());

        assert!(html.contains("doesn't change the packages the project installs"));
        assert!(html.contains("<title>Yarn report · yarnpkg/zpm#42</title>"));
        assert!(html.contains("href=\"https://github.com/yarnpkg/zpm/pull/42\""));
        assert!(!html.contains("id=\"updated\""));
    }

    #[test]
    fn it_should_escape_what_comes_from_the_registry() {
        let mut report
            = report();

        report.packages.updated.push(update());

        let html
            = render(&report);

        assert!(html.contains("&lt;b&gt;someone&lt;/b&gt;"));
        assert!(!html.contains("<b>someone</b>"));
        assert!(!html.contains("<script"));
    }

    #[test]
    fn it_should_link_to_the_comparison_when_the_diff_isnt_inlined() {
        let mut report
            = report();

        report.packages.updated.push(update());

        let html
            = render(&report);

        assert!(html.contains("<div class=\"row\" data-kind=\"major\" data-direct>"));
        assert!(html.contains("href=\"https://v6.yarnpkg.com/package/left-pad/2.0.0..1.0.0/compare\""));
        assert!(html.contains("⚠ WTFPL → MIT"));
        assert!(html.contains("↓ 1.2M / week"));
    }

    #[test]
    fn it_should_inline_short_diffs_behind_a_toggle() {
        let mut report
            = report();

        let mut update
            = update();

        update.diff = Some(PackageDiff {
            files_changed: 1,
            additions: 1,
            deletions: 1,
            files: Some(vec![FileDiff {
                path: "index.js".to_string(),
                status: FileStatus::Modified,
                additions: 1,
                deletions: 1,
                binary: false,
                hunks: vec![DiffHunk {
                    old_start: 1,
                    old_lines: 1,
                    new_start: 1,
                    new_lines: 1,
                    lines: vec![
                        DiffLine {kind: LineKind::Remove, old_line: Some(1), new_line: None, text: "module.exports = a < b;".to_string()},
                        DiffLine {kind: LineKind::Add, old_line: None, new_line: Some(1), text: "module.exports = a > b;".to_string()},
                    ],
                }],
            }]),
        });

        report.packages.updated.push(update);

        let html
            = render(&report);

        assert!(html.contains("<details class=\"row\" data-kind=\"major\" data-direct><summary class=\"row-main\">"));
        assert!(html.contains("<div class=\"l d\"><i>1</i><i></i><code>module.exports = a &lt; b;</code></div>"));
        assert!(html.contains("<div class=\"l a\"><i></i><i>1</i><code>module.exports = a &gt; b;</code></div>"));
    }

    #[test]
    fn it_should_not_link_to_urls_that_arent_websites() {
        assert!(external_link("javascript:alert(1)", "", "x").is_none());
        assert!(external_link("https://example.org/?a=1&b=2", "", "x").unwrap().contains("href=\"https://example.org/?a=1&amp;b=2\""));
    }

    #[test]
    fn it_should_list_the_new_sources() {
        let mut report
            = report();

        report.sources.added.push(NewSource {
            source: Source {
                kind: SourceKind::Git,
                location: "https://github.com/foo/bar.git".to_string(),
            },
            packages: vec!["bar@1.0.0".to_string()],
            package_count: 3,
        });

        let html
            = render(&report);

        assert!(html.contains("<span class=\"source-kind\">git repository</span>"));
        assert!(html.contains("Serves 3 packages: <code>bar@1.0.0</code>, and 2 more"));
    }

    #[test]
    fn it_should_offer_the_commands_that_record_another_release_strategy() {
        let mut report
            = report();

        report.releases.workspaces.push(WorkspaceRelease {
            name: "@my/pkg".to_string(),
            path: "packages/pkg".to_string(),
            decision: ReleaseDecision::Release,
            strategy: Some("minor".to_string()),
            previous_version: None,
            current_version: Some("1.0.0".to_string()),
            next_version: Some("1.1.0".to_string()),
            kind: Some(UpdateKind::Minor),
        });

        let html
            = render(&report);

        // What's recorded is selected, and picking it doesn't print anything
        assert!(html.contains("<input type=\"radio\" name=\"r0\" id=\"r0-minor\" checked data-recorded>"));
        assert!(!html.contains("data-for=\"r0-minor\""));

        assert!(html.contains("<code data-for=\"r0-major\">yarn workspace @my/pkg version major --deferred</code>"));
        assert!(html.contains(".card:has(#r0-major:checked) [data-for=\"r0-major\"]"));
    }
}
