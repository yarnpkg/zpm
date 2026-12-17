//! Renders a report as a page that stands on its own. The viewers it's
//! meant for (the pull request artifacts of GitHub, first of all) show it
//! in a sandbox that doesn't run scripts and doesn't load anything from
//! the network: the page ships its styles, and everything that reacts to
//! the reader is made of `<details>`, checkboxes, and selectors.

use std::fmt::Write;

use super::{
    diff::{FileDiff, FileStatus, LineKind, PackageDiff},
    packages::{Origin, PackageAddition, PackageRemoval, PackageUpdate, UpdateKind},
    releases::{ReleaseChanges, ReleaseDecision, WorkspaceRelease},
    sources::SourceChanges,
    ChangeReport,
};

const STYLESHEET: &str = include_str!("assets/report.css");
const LOGO: &str = include_str!("assets/logo.svg");

const WEBSITE_URL: &str = "https://v6.yarnpkg.com";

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

    html.push_str("<header class=\"head\">\n");
    let _ = write!(html, "<div class=\"brand\">{}<span class=\"brand-name\">yarn</span><span class=\"brand-tag\">report</span></div>\n", LOGO.trim());

    let eyebrow = match &project.repository {
        Some(repository) => escape(repository),
        None => "Change report".to_string(),
    };

    let _ = write!(html, "<p class=\"eyebrow\">{}</p>\n", eyebrow);

    let title = match project.pull_request {
        Some(number) => {
            let label
                = format!("Pull request <span class=\"dim\">#{}</span>", number);

            project.repository_url.as_ref()
                .and_then(|repository_url| external_link(&format!("{}/pull/{}", repository_url, number), "", &label))
                .unwrap_or(label)
        },

        None => escape(&project.name),
    };

    let _ = write!(html, "<h1>{}</h1>\n", title);

    html.push_str("<p class=\"lead\">What this branch changes that its diff doesn't make easy to read: the packages the project installs, where they are downloaded from, and the workspaces it releases.</p>\n");

    html.push_str("<div class=\"range\">");
    render_commit(html, report, "base", &project.base);

    if let Some(head) = &project.head {
        html.push_str("<span class=\"sep\">→</span>");
        render_commit(html, report, "head", head);
    }

    if project.uncommitted {
        html.push_str("<span>+ uncommitted changes</span>");
    }

    let _ = write!(html, "<span class=\"sep\">·</span><span>{}</span>", escape(&project.generated_at));
    html.push_str("</div>\n</header>\n");
}

fn render_tile(html: &mut String, target: Option<&str>, tone: &str, label: &str, value: &str, note: &str) {
    let (open, close) = match target {
        Some(target) => (format!("<a class=\"tile\" href=\"#{}\" data-tone=\"{}\">", target, tone), "</a>"),
        None => (format!("<div class=\"tile\" data-tone=\"{}\">", tone), "</div>"),
    };

    let _ = write!(
        html,
        "{}<span class=\"tile-label\">{}</span><span class=\"tile-value\">{}</span><span class=\"tile-note\">{}</span>{}\n",
        open, label, value, note, close,
    );
}

fn count_kind(updates: &[PackageUpdate], kind: UpdateKind) -> usize {
    updates.iter()
        .filter(|update| update.kind == kind)
        .count()
}

fn render_tiles(html: &mut String, report: &ChangeReport) {
    let packages
        = &report.packages;

    html.push_str("<nav class=\"tiles\" aria-label=\"Summary\">\n");

    let kinds = [
        UpdateKind::Major,
        UpdateKind::Downgrade,
        UpdateKind::Minor,
        UpdateKind::Patch,
        UpdateKind::Prerelease,
        UpdateKind::Changed,
    ];

    let breakdown = kinds.iter()
        .map(|kind| (kind, count_kind(&packages.updated, *kind)))
        .filter(|(_, count)| *count > 0)
        .map(|(kind, count)| format!("<span class=\"t-{}\">{} {}</span>", kind.label(), count, kind.label()))
        .collect::<Vec<_>>();

    match packages.updated.is_empty() {
        true => render_tile(html, None, "quiet", "Updated", "0", "No package changed version"),
        false => render_tile(html, Some("updated"), "", "Updated", &format_number(packages.updated.len() as u64), &breakdown.join(" · ")),
    }

    match packages.added.is_empty() && packages.removed.is_empty() {
        true => render_tile(html, None, "quiet", "Added / removed", "0", "Same set of packages"),
        false => {
            let value = format!(
                "<span class=\"t-add\">+{}</span> <span class=\"t-del\">−{}</span>",
                format_number(packages.added.len() as u64),
                format_number(packages.removed.len() as u64),
            );

            let target = match packages.added.is_empty() {
                true => "removed",
                false => "added",
            };

            render_tile(html, Some(target), "", "Added / removed", &value, "packages in the lockfile");
        },
    }

    match report.sources.added.is_empty() {
        true => render_tile(html, None, "quiet", "New sources", "0", "Nothing new to trust"),
        false => {
            let mut kinds: Vec<&str>
                = Vec::new();

            for source in &report.sources.added {
                if !kinds.contains(&source.source.kind.label()) {
                    kinds.push(source.source.kind.label());
                }
            }

            render_tile(html, Some("sources"), "warning", "New sources", &format_number(report.sources.added.len() as u64), &escape(&kinds.join(", ")));
        },
    }

    let releases
        = &report.releases;

    let released
        = releases.count(ReleaseDecision::Release) + releases.count(ReleaseDecision::Bumped);
    let undecided
        = releases.count(ReleaseDecision::Undecided);
    let declined
        = releases.count(ReleaseDecision::Declined);

    match releases.workspaces.is_empty() {
        true => render_tile(html, None, "quiet", "Releases", "0", "No workspace released"),
        false => {
            let mut notes
                = Vec::new();

            if undecided > 0 {
                notes.push(format!("<span class=\"t-minor\">{} undecided</span>", undecided));
            }

            if declined > 0 {
                notes.push(format!("{} declined", declined));
            }

            if notes.is_empty() {
                notes.push(match released {
                    1 => "workspace to release".to_string(),
                    _ => "workspaces to release".to_string(),
                });
            }

            render_tile(html, Some("releases"), "", "Releases", &format_number(released as u64), &notes.join(" · "));
        },
    }

    html.push_str("</nav>\n");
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

fn render_dependents_pill(html: &mut String, dependents: &[String]) {
    if dependents.is_empty() {
        return;
    }

    let _ = write!(
        html,
        "<span class=\"pill\" data-tone=\"accent\" title=\"A dependency of {}\">direct</span>",
        escape(&dependents.join(", ")),
    );
}

fn render_deprecation_pill(html: &mut String, deprecated: Option<&String>) {
    if let Some(message) = deprecated {
        let _ = write!(html, "<span class=\"pill\" data-tone=\"danger\" title=\"{}\">deprecated</span>", escape(message));
    }
}

/// What the registry says of a package: its license, who wrote it, and how
/// many people download it.
fn render_registry_meta(html: &mut String, license: Option<&String>, previous_license: Option<&String>, author: Option<&String>, weekly_downloads: Option<u64>) {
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

fn render_update(html: &mut String, update: &PackageUpdate) {
    let inline_files
        = update.diff.as_ref().and_then(|package_diff| package_diff.files.as_deref());

    // Only the rows that have something to unfold are made to be clicked
    let (row_tag, main_tag) = match inline_files {
        Some(_) => ("details", "summary"),
        None => ("div", "div"),
    };

    let direct = match update.dependents.is_empty() {
        true => "",
        false => " data-direct",
    };

    let _ = write!(html, "<{} class=\"row\" data-kind=\"{}\"{}><{} class=\"row-main\">", row_tag, update.kind.label(), direct, main_tag);
    let _ = write!(html, "<span class=\"kind\" data-kind=\"{}\">{}</span>", update.kind.label(), update.kind.label());

    html.push_str("<span class=\"pkg\">");
    render_package_name(html, &update.name, update.url.as_deref());

    match update.kind {
        UpdateKind::Changed => {
            let _ = write!(html, "<span class=\"ver\"><span class=\"to\">{}</span></span>", escape(&update.to.version));
        },

        _ => {
            let _ = write!(
                html,
                "<span class=\"ver\"><span class=\"from\">{}</span><span class=\"arrow\">→</span><span class=\"to\">{}</span></span>",
                escape(&update.from.version),
                escape(&update.to.version),
            );
        },
    }

    render_dependents_pill(html, &update.dependents);

    if update.from_kept && update.kind != UpdateKind::Changed {
        let _ = write!(
            html,
            "<span class=\"pill\" title=\"Other packages still depend on {}, which stays installed\">{} kept</span>",
            escape(&update.from.version),
            escape(&update.from.version),
        );
    }

    render_deprecation_pill(html, update.info.as_ref().and_then(|info| info.deprecated.as_ref()));
    html.push_str("</span>");

    html.push_str("<span class=\"meta\">");

    render_registry_meta(
        html,
        update.info.as_ref().and_then(|info| info.license.as_ref()),
        update.previous_license.as_ref(),
        update.info.as_ref().and_then(|info| info.author.as_ref()),
        update.info.as_ref().and_then(|info| info.weekly_downloads),
    );

    // What a version is fetched through only matters when it's not just
    // the version itself
    if update.origin != Origin::Npm || update.kind == UpdateKind::Changed {
        let _ = write!(html, "<span class=\"ref\" title=\"Was {}\">{}</span>", escape(&update.from.reference), escape(&update.to.reference));
    }

    html.push_str("</span>");

    html.push_str("<span class=\"row-end\">");

    if let Some(package_diff) = &update.diff {
        html.push_str(&stat(package_diff.additions, package_diff.deletions));
    }

    match inline_files {
        Some(_) => {
            html.push_str("<span class=\"action\"><span class=\"chevron\">›</span><span class=\"when-closed\">Diff</span><span class=\"when-open\">Hide</span></span>");
        },

        None => {
            if let Some(link) = update.compare_url.as_deref().and_then(|url| external_link(url, "action", "Compare ↗")) {
                html.push_str(&link);
            }
        },
    }

    html.push_str("</span>");
    let _ = write!(html, "</{}>", main_tag);

    if let (Some(package_diff), Some(files)) = (&update.diff, inline_files) {
        render_diff(html, package_diff, files, update.compare_url.as_deref());
    }

    let _ = write!(html, "</{}>\n", row_tag);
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

fn render_updates(html: &mut String, updates: &[PackageUpdate]) {
    if updates.is_empty() {
        return;
    }

    html.push_str("<section class=\"card\" id=\"updated\">\n");

    let kinds = [
        UpdateKind::Major,
        UpdateKind::Downgrade,
        UpdateKind::Minor,
        UpdateKind::Patch,
        UpdateKind::Prerelease,
        UpdateKind::Changed,
    ];

    let present_kinds = kinds.iter()
        .map(|kind| (kind.label(), count_kind(updates, *kind)))
        .filter(|(_, count)| *count > 0)
        .collect::<Vec<_>>();

    let direct_count = updates.iter()
        .filter(|update| !update.dependents.is_empty())
        .count();

    let has_kind_filters
        = present_kinds.len() > 1;
    let has_direct_filter
        = direct_count > 0 && direct_count < updates.len();

    // The inputs come before everything they filter, since that's the
    // only direction selectors can look in
    if has_kind_filters {
        html.push_str("<input class=\"f\" type=\"radio\" name=\"f-kind\" id=\"f-all\" checked>");

        for (label, _) in &present_kinds {
            let _ = write!(html, "<input class=\"f\" type=\"radio\" name=\"f-kind\" id=\"f-{}\">", label);
        }
    }

    if has_direct_filter {
        html.push_str("<input class=\"f\" type=\"checkbox\" id=\"f-direct\">");
    }

    let _ = write!(html, "\n<header class=\"card-head\"><h2>Updated packages<span class=\"count\">{}</span></h2>", format_number(updates.len() as u64));

    if has_kind_filters || has_direct_filter {
        html.push_str("<div class=\"chips\">");

        if has_kind_filters {
            html.push_str("<label class=\"chip\" for=\"f-all\">all</label>");

            for (label, count) in &present_kinds {
                let _ = write!(html, "<label class=\"chip\" for=\"f-{}\">{}<b>{}</b></label>", label, label, count);
            }
        }

        if has_direct_filter {
            let _ = write!(html, "<label class=\"chip chip-split\" for=\"f-direct\" title=\"Only show the packages that workspaces depend on themselves\">direct only<b>{}</b></label>", direct_count);
        }

        html.push_str("</div>");
    }

    html.push_str("</header>\n<div class=\"rows\">\n");
    render_rows(html, updates, "updates", render_update);
    html.push_str("</div>\n</section>\n");
}

fn render_addition(html: &mut String, addition: &PackageAddition) {
    let direct = match addition.dependents.is_empty() {
        true => "",
        false => " data-direct",
    };

    let _ = write!(html, "<div class=\"row\"{}><div class=\"row-main\">", direct);

    html.push_str("<span class=\"pkg\">");
    render_package_name(html, &addition.name, addition.url.as_deref());
    let _ = write!(html, "<span class=\"ver\"><span class=\"to\">{}</span></span>", escape(&addition.locked.version));
    render_dependents_pill(html, &addition.dependents);
    render_deprecation_pill(html, addition.info.as_ref().and_then(|info| info.deprecated.as_ref()));
    html.push_str("</span>");

    html.push_str("<span class=\"meta\">");

    render_registry_meta(
        html,
        addition.info.as_ref().and_then(|info| info.license.as_ref()),
        None,
        addition.info.as_ref().and_then(|info| info.author.as_ref()),
        addition.info.as_ref().and_then(|info| info.weekly_downloads),
    );

    if addition.origin != Origin::Npm {
        let _ = write!(html, "<span class=\"ref\">{}</span>", escape(&addition.locked.reference));
    }

    html.push_str("</span>");

    if let Some(description) = addition.info.as_ref().and_then(|info| info.description.as_ref()) {
        let _ = write!(html, "<span class=\"desc\">{}</span>", escape(description));
    }

    html.push_str("</div></div>\n");
}

fn render_additions(html: &mut String, additions: &[PackageAddition]) {
    if additions.is_empty() {
        return;
    }

    html.push_str("<section class=\"card\" id=\"added\">\n");
    let _ = write!(html, "<header class=\"card-head\"><h2>Added packages<span class=\"count\">{}</span></h2></header>\n", format_number(additions.len() as u64));
    html.push_str("<div class=\"rows\" data-layout=\"plain\">\n");
    render_rows(html, additions, "packages", render_addition);
    html.push_str("</div>\n</section>\n");
}

fn render_removal(html: &mut String, removal: &PackageRemoval) {
    let _ = write!(html, "<span class=\"tag\">{}<span class=\"tag-version\">@{}</span>", escape(&removal.name), escape(&removal.version));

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
    if sources.added.is_empty() && sources.known.is_empty() {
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

fn render_footer(html: &mut String) {
    let _ = write!(
        html,
        "<footer class=\"foot\"><span>Generated by <code>yarn report</code> · Yarn {}</span><a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">v6.yarnpkg.com</a></footer>\n",
        escape(&zpm_switch::get_bin_version()),
        WEBSITE_URL,
    );
}

pub fn render(report: &ChangeReport) -> String {
    let mut body
        = String::new();

    render_header(&mut body, report);
    render_tiles(&mut body, report);
    render_notes(&mut body, report);

    if report.is_empty() {
        body.push_str("<section class=\"card\"><p class=\"empty\">This branch doesn't change the packages the project installs, and doesn't release any workspace.</p></section>\n");
    }

    render_updates(&mut body, &report.packages.updated);
    render_additions(&mut body, &report.packages.added);
    render_removals(&mut body, &report.packages.removed);
    render_sources(&mut body, &report.sources);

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
    use zpm_primitives::Locator;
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
            origin: Origin::Npm,
            kind: UpdateKind::Major,
            from: locked("left-pad@npm:1.0.0", "1.0.0"),
            to: locked("left-pad@npm:2.0.0", "2.0.0"),
            from_kept: false,
            dependents: vec!["my-project".to_string()],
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
