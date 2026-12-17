//! What changed in the files of a package between two of its versions.
//!
//! The report can only carry the changes that are short enough to be read
//! there; the others are counted, and left to a page made to browse them.

use std::{collections::BTreeMap, time::Duration};

use serde::Serialize;
use zpm_formats::iter_ext::IterExt;
use zpm_primitives::{Locator, Reference};
use zpm_utils::ToFileString;

use crate::{
    error::Error,
    http_npm::{self, AuthorizationMode, GetAuthorizationOptions, NpmHttpParams},
    npm,
    project::Project,
};

/// Packages larger than this aren't downloaded just to be compared.
pub const MAX_COMPARED_PACKAGE_SIZE: u64 = 5 * 1024 * 1024;

/// Files larger than this are counted as changed without being compared.
const MAX_COMPARED_FILE_SIZE: usize = 256 * 1024;

/// What a diff can amount to and still be part of the report.
const MAX_INLINE_FILES: usize = 30;
const MAX_INLINE_LINES: usize = 400;
const MAX_INLINE_BYTES: usize = 48 * 1024;

const MAX_LINE_LENGTH: usize = 400;
const CONTEXT_LINES: usize = 3;

/// Comparing two files is quadratic in the worst case; past this deadline
/// the diff stops looking for the shortest way to tell the changes.
const DIFF_DEADLINE: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FileStatus {
    Added,
    Removed,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LineKind {
    Context,
    Add,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffHunk {
    pub old_start: usize,
    pub old_lines: usize,
    pub new_start: usize,
    pub new_lines: usize,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub path: String,
    pub status: FileStatus,
    pub additions: usize,
    pub deletions: usize,
    pub binary: bool,
    pub hunks: Vec<DiffHunk>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageDiff {
    pub files_changed: usize,
    pub additions: usize,
    pub deletions: usize,

    /// The changes themselves, when they're short enough to be read in the
    /// report
    pub files: Option<Vec<FileDiff>>,
}

impl PackageDiff {
    /// How much room the changes take in the report.
    pub fn inline_size(&self) -> usize {
        self.files.iter()
            .flatten()
            .flat_map(|file| file.hunks.iter())
            .flat_map(|hunk| hunk.lines.iter())
            .map(|line| line.text.len())
            .sum()
    }

    pub fn drop_files(&mut self) {
        self.files = None;
    }
}

pub type PackageFiles = BTreeMap<String, Vec<u8>>;

fn is_binary(data: &[u8]) -> bool {
    data.contains(&0) || std::str::from_utf8(data).is_err()
}

fn clip_line(line: &str) -> String {
    let line
        = line.trim_end_matches(['\n', '\r']);

    if line.len() <= MAX_LINE_LENGTH {
        return line.to_string();
    }

    let mut end
        = MAX_LINE_LENGTH;

    while !line.is_char_boundary(end) {
        end -= 1;
    }

    format!("{}…", &line[..end])
}

fn count_lines(text: &str) -> usize {
    text.lines().count()
}

fn diff_text(path: &str, old: &str, new: &str) -> FileDiff {
    let diff
        = similar::TextDiff::configure()
            .timeout(DIFF_DEADLINE)
            .diff_lines(old, new);

    let mut file = FileDiff {
        path: path.to_string(),
        status: FileStatus::Modified,
        additions: 0,
        deletions: 0,
        binary: false,
        hunks: Vec::new(),
    };

    for group in diff.grouped_ops(CONTEXT_LINES) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            continue;
        };

        let old_range
            = first.old_range().start..last.old_range().end;
        let new_range
            = first.new_range().start..last.new_range().end;

        let mut hunk = DiffHunk {
            old_start: old_range.start + 1,
            old_lines: old_range.len(),
            new_start: new_range.start + 1,
            new_lines: new_range.len(),
            lines: Vec::new(),
        };

        for op in &group {
            for change in diff.iter_changes(op) {
                let kind = match change.tag() {
                    similar::ChangeTag::Equal => LineKind::Context,
                    similar::ChangeTag::Insert => LineKind::Add,
                    similar::ChangeTag::Delete => LineKind::Remove,
                };

                match kind {
                    LineKind::Add => file.additions += 1,
                    LineKind::Remove => file.deletions += 1,
                    LineKind::Context => {},
                }

                hunk.lines.push(DiffLine {
                    kind,
                    old_line: change.old_index().map(|index| index + 1),
                    new_line: change.new_index().map(|index| index + 1),
                    text: clip_line(change.value()),
                });
            }
        }

        file.hunks.push(hunk);
    }

    file
}

/// A file that only one of the two versions has; the content of the files
/// that appeared is shown as one hunk of added lines.
fn diff_one_sided(path: &str, status: FileStatus, text: &str) -> FileDiff {
    let line_count
        = count_lines(text);

    let mut file = FileDiff {
        path: path.to_string(),
        status,
        additions: 0,
        deletions: 0,
        binary: false,
        hunks: Vec::new(),
    };

    match status {
        FileStatus::Added => {
            file.additions = line_count;

            if line_count > 0 {
                file.hunks.push(DiffHunk {
                    old_start: 0,
                    old_lines: 0,
                    new_start: 1,
                    new_lines: line_count,
                    lines: text.lines().enumerate().map(|(index, line)| DiffLine {
                        kind: LineKind::Add,
                        old_line: None,
                        new_line: Some(index + 1),
                        text: clip_line(line),
                    }).collect(),
                });
            }
        },

        _ => {
            file.deletions = line_count;
        },
    }

    file
}

/// Compares the files of two versions of a package.
pub fn diff_files(old: &PackageFiles, new: &PackageFiles) -> PackageDiff {
    let mut package_diff
        = PackageDiff::default();

    let mut files
        = Vec::new();

    // Whether everything that changed could be told so far
    let mut is_complete
        = true;

    let paths
        = old.keys()
            .chain(new.keys())
            .collect::<std::collections::BTreeSet<_>>();

    for path in paths {
        let old_data
            = old.get(path);
        let new_data
            = new.get(path);

        if old_data == new_data {
            continue;
        }

        package_diff.files_changed += 1;

        let status = match (old_data, new_data) {
            (None, Some(_)) => FileStatus::Added,
            (Some(_), None) => FileStatus::Removed,
            _ => FileStatus::Modified,
        };

        let old_data
            = old_data.map(|data| data.as_slice()).unwrap_or_default();
        let new_data
            = new_data.map(|data| data.as_slice()).unwrap_or_default();

        if is_binary(old_data) || is_binary(new_data) {
            files.push(FileDiff {
                path: path.clone(),
                status,
                additions: 0,
                deletions: 0,
                binary: true,
                hunks: Vec::new(),
            });

            continue;
        }

        if old_data.len().max(new_data.len()) > MAX_COMPARED_FILE_SIZE {
            is_complete = false;
            continue;
        }

        // Both were checked to be valid UTF-8 by `is_binary`
        let old_text
            = std::str::from_utf8(old_data).unwrap_or_default();
        let new_text
            = std::str::from_utf8(new_data).unwrap_or_default();

        let file = match status {
            FileStatus::Added => diff_one_sided(path, status, new_text),
            FileStatus::Removed => diff_one_sided(path, status, old_text),
            FileStatus::Modified => diff_text(path, old_text, new_text),
        };

        package_diff.additions += file.additions;
        package_diff.deletions += file.deletions;

        files.push(file);
    }

    let line_count
        = files.iter()
            .flat_map(|file| file.hunks.iter())
            .map(|hunk| hunk.lines.len())
            .sum::<usize>();

    package_diff.files = Some(files);

    let is_short
        = is_complete
            && package_diff.files_changed <= MAX_INLINE_FILES
            && line_count <= MAX_INLINE_LINES
            && package_diff.inline_size() <= MAX_INLINE_BYTES;

    if !is_short {
        package_diff.drop_files();
    }

    package_diff
}

/// Downloads a version of a package from its registry and returns its
/// files; none for the packages that don't come from a npm registry, and
/// for the ones that are too large to be compared.
pub async fn fetch_package_files(project: &Project, locator: &Locator) -> Result<Option<PackageFiles>, Error> {
    let (ident, version, url) = match &locator.reference {
        Reference::Shorthand(params) => (&locator.ident, &params.version, None),
        Reference::Registry(params) => (&params.ident, &params.version, params.url.as_ref()),
        _ => return Ok(None),
    };

    let registry
        = http_npm::get_registry_for_ident(&project.config, Some(ident), false)?;

    // Same as when installing: the tarballs that aren't where the registry
    // conventionally serves them from are fetched from their own url
    let (fetch_registry, fetch_path) = match url {
        Some(url) => ("".to_string(), url.0.clone()),
        None => (registry.to_string(), npm::registry_url_for_package_data(ident, version)),
    };

    let authorization
        = http_npm::get_authorization(&GetAuthorizationOptions {
            configuration: &project.config,
            http_client: &project.http_client,
            registry,
            ident: Some(ident),
            auth_mode: AuthorizationMode::RespectConfiguration,
            allow_oidc: false,
        }).await?;

    let bytes
        = http_npm::get_uncached(&NpmHttpParams {
            http_client: &project.http_client,
            registry: &fetch_registry,
            path: &fetch_path,
            authorization: authorization.as_deref(),
            otp: None,
        }).await?;

    // Registries don't all say how large their packages are, so the size
    // is checked again on what they actually sent
    if bytes.len() as u64 > MAX_COMPARED_PACKAGE_SIZE {
        return Ok(None);
    }

    let files = tokio::task::spawn_blocking(move || -> Result<Option<PackageFiles>, Error> {
        let tar_data
            = zpm_formats::tar::unpack_tgz(&bytes)?;

        if tar_data.len() as u64 > MAX_COMPARED_PACKAGE_SIZE * 2 {
            return Ok(None);
        }

        let files
            = zpm_formats::tar::entries_from_tar(&tar_data)?
                .into_iter()
                .strip_first_segment()
                .map(|entry| (entry.name.to_file_string(), entry.data.into_owned()))
                .collect();

        Ok(Some(files))
    }).await??;

    Ok(files)
}

/// Compares two versions of a package fetched from a npm registry.
pub async fn fetch_package_diff(project: &Project, from: &Locator, to: &Locator) -> Result<Option<PackageDiff>, Error> {
    let (old_files, new_files)
        = futures::future::try_join(fetch_package_files(project, from), fetch_package_files(project, to)).await?;

    let (Some(old_files), Some(new_files)) = (old_files, new_files) else {
        return Ok(None);
    };

    let package_diff
        = tokio::task::spawn_blocking(move || diff_files(&old_files, &new_files)).await?;

    Ok(Some(package_diff))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(entries: &[(&str, &str)]) -> PackageFiles {
        entries.iter()
            .map(|(path, content)| (path.to_string(), content.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn reports_nothing_for_identical_packages() {
        let package
            = files(&[("index.js", "module.exports = 1;\n")]);

        let package_diff
            = diff_files(&package, &package);

        assert_eq!(package_diff.files_changed, 0);
        assert_eq!(package_diff.files, Some(Vec::new()));
    }

    #[test]
    fn tells_the_lines_that_changed() {
        let old
            = files(&[("index.js", "a\nb\nc\nd\ne\nf\ng\nh\n")]);
        let new
            = files(&[("index.js", "a\nb\nc\nd\nE\nf\ng\nh\n")]);

        let package_diff
            = diff_files(&old, &new);

        assert_eq!((package_diff.files_changed, package_diff.additions, package_diff.deletions), (1, 1, 1));

        let files
            = package_diff.files.unwrap();
        let hunk
            = &files[0].hunks[0];

        assert_eq!(files[0].status, FileStatus::Modified);
        assert_eq!((hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines), (2, 7, 2, 7));

        let changed = hunk.lines.iter()
            .filter(|line| line.kind != LineKind::Context)
            .map(|line| (line.kind, line.old_line, line.new_line, line.text.as_str()))
            .collect::<Vec<_>>();

        assert_eq!(changed, vec![
            (LineKind::Remove, Some(5), None, "e"),
            (LineKind::Add, None, Some(5), "E"),
        ]);
    }

    #[test]
    fn tells_the_files_that_appeared_and_disappeared() {
        let old
            = files(&[("old.js", "one\ntwo\n"), ("same.js", "same\n")]);
        let new
            = files(&[("new.js", "one\ntwo\nthree\n"), ("same.js", "same\n")]);

        let package_diff
            = diff_files(&old, &new);

        assert_eq!((package_diff.files_changed, package_diff.additions, package_diff.deletions), (2, 3, 2));

        let files
            = package_diff.files.unwrap();

        assert_eq!(files[0].path, "new.js");
        assert_eq!(files[0].status, FileStatus::Added);
        assert_eq!(files[0].hunks[0].lines.len(), 3);

        assert_eq!(files[1].path, "old.js");
        assert_eq!(files[1].status, FileStatus::Removed);
        assert!(files[1].hunks.is_empty());
    }

    #[test]
    fn doesnt_show_binary_files() {
        let old: PackageFiles
            = BTreeMap::from([("logo.png".to_string(), vec![0x89, 0x50, 0x4e, 0x47, 0x00, 0x01])]);
        let new: PackageFiles
            = BTreeMap::from([("logo.png".to_string(), vec![0x89, 0x50, 0x4e, 0x47, 0x00, 0x02])]);

        let package_diff
            = diff_files(&old, &new);

        let files
            = package_diff.files.unwrap();

        assert_eq!(package_diff.files_changed, 1);
        assert!(files[0].binary);
        assert!(files[0].hunks.is_empty());
    }

    #[test]
    fn leaves_large_diffs_out_of_the_report() {
        let old_text
            = (0..1000).map(|index| format!("old line {}\n", index)).collect::<String>();
        let new_text
            = (0..1000).map(|index| format!("new line {}\n", index)).collect::<String>();

        let package_diff
            = diff_files(&files(&[("index.js", &old_text)]), &files(&[("index.js", &new_text)]));

        assert_eq!((package_diff.files_changed, package_diff.additions, package_diff.deletions), (1, 1000, 1000));
        assert_eq!(package_diff.files, None);
    }

    #[test]
    fn clips_the_lines_that_are_too_long_to_be_read() {
        let old
            = files(&[("index.min.js", "short\n")]);
        let new
            = files(&[("index.min.js", &format!("{}\n", "é".repeat(MAX_LINE_LENGTH)))]);

        let package_diff
            = diff_files(&old, &new);

        let files
            = package_diff.files.unwrap();
        let added = files[0].hunks[0].lines.iter()
            .find(|line| line.kind == LineKind::Add)
            .unwrap();

        assert!(added.text.ends_with('…'));
        assert!(added.text.len() <= MAX_LINE_LENGTH + '…'.len_utf8());
    }
}
