use std::collections::{BTreeMap, BTreeSet, HashSet};

use itertools::Itertools;
use zpm_parsers::JsonDocument;
use zpm_primitives::Ident;
use zpm_utils::Path;

use crate::{error::Error, lockfile::Lockfile, lockfile_tree::{TreeRevision, WorkspaceManifests, find_changed_workspaces}, manifest::{Manifest, helpers::parse_manifest_from_bytes}, project::{Project, LOCKFILE_NAME, MANIFEST_NAME}, script::ScriptEnvironment};

pub fn find_root(initial_cwd: &Path) -> Result<Path, Error> {
    // Note: We can't just use `git rev-parse --show-toplevel`, because on Windows
    // it may return long paths even when the cwd uses short paths.

    for parent in initial_cwd.iter_path().rev() {
        let git_path = parent
            .with_join_str(".git");

        if git_path.fs_exists() {
            return Ok(parent);
        }
    }

    Err(Error::NoGitRoot)
}

pub async fn get_commit_title(root: &Path, hash: &str) -> Result<String, Error> {
    let title = ScriptEnvironment::new()?
        .with_cwd(root.clone())
        .run_exec("git", ["show", "--quiet", "--pretty=format:%s", hash])
        .await?
        .ok()?
        .stdout_text()?;

    Ok(title)
}

pub async fn get_commit_hash(target: &Path, hash: &str) -> Result<String, Error> {
    let mut env
        = ScriptEnvironment::new()?
            .with_cwd(target.clone());

    let result = env
        .run_exec("git", ["rev-parse", "--short", hash]).await?
        .ok()?
        .stdout_text()?;

    Ok(result)
}

pub async fn fetch_remotes(root: &Path) -> Result<Vec<String>, Error> {
    let result = ScriptEnvironment::new()?
        .with_cwd(root.clone())
        .run_exec("git", ["remote"])
        .await?
        .ok()?
        .stdout_text()?;

    let remotes = result
        .lines()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();

    Ok(remotes)
}

pub async fn fetch_branch_base(project: &Project) -> Result<String, Error> {
    fetch_branch_base_of(project, "HEAD").await
}

/// The merge base between `head` and the first of the `changesetBaseRefs`
/// branches (or their remote counterparts) that exists.
pub async fn fetch_branch_base_of(project: &Project, head: &str) -> Result<String, Error> {
    let base_refs
        = project.config.settings.changeset_base_refs.iter()
            .map(|s| s.value.to_string())
            .collect_vec();

    let remotes
        = fetch_remotes(&project.project_cwd).await?;

    let mut branches
        = base_refs.clone();

    for remote in &remotes {
        for base_ref in &base_refs {
            branches.push(format!("{}/{}", remote, base_ref));
        }
    }

    loop {
        if branches.is_empty() {
            return Err(Error::NoMergeBaseFound(base_refs));
        }

        let mut args
            = vec!["merge-base".to_string(), head.to_string()];

        args.extend(branches.clone());

        let result = ScriptEnvironment::new()?
            .with_cwd(project.project_cwd.clone())
            .with_env_variable("LANG", "en_US")
            .run_exec("git", &args)
            .await?;

        if result.success() {
            return Ok(result.stdout_text()?);
        }

        let output
            = result.output();
        let stderr
            = String::from_utf8_lossy(&output.stderr);

        if let Some(invalid_branch) = parse_invalid_object_name(&stderr) {
            branches.retain(|b| b != &invalid_branch);
        } else {
            return Err(Error::NoMergeBaseFound(base_refs.clone()));
        }
    }
}

fn parse_invalid_object_name(stderr: &str) -> Option<String> {
    for line in stderr.lines() {
        let line
            = line.trim();

        for prefix in ["fatal: Not a valid object name ", "error: Not a valid object name "] {
            if let Some(rest) = line.strip_prefix(prefix) {
                return Some(rest.trim().to_string());
            }
        }
    }

    None
}

pub async fn fetch_base(root: &Path, base_refs: &[&str]) -> Result<String, Error> {
    let mut ancestor_bases
        = Vec::new();

    for &candidate in base_refs {
        let code = ScriptEnvironment::new()?
            .with_cwd(root.clone())
            .run_exec("git", ["merge-base", candidate, "HEAD"])
            .await?;

        if code.success() {
            ancestor_bases.push(candidate);
        }
    }

    if ancestor_bases.is_empty() {
        let base_refs = base_refs.iter()
            .map(|s| s.to_string())
            .collect();

        return Err(Error::NoMergeBaseFound(base_refs));
    }

    let merge_base_args = ["merge-base", "HEAD"].iter()
        .chain(ancestor_bases.iter())
        .collect::<Vec<_>>();

    let merge_base = ScriptEnvironment::new()?
        .with_cwd(root.clone())
        .run_exec("git", merge_base_args)
        .await?
        .ok()?
        .stdout_text()?;

    Ok(merge_base)
}

pub async fn fetch_changed_workspaces(project: &Project, since: Option<&str>) -> Result<BTreeMap<Ident, BTreeSet<Path>>, Error> {
    let since_ref = match since {
        Some(since) => since.to_string(),
        None => fetch_branch_base(project).await?,
    };

    let changed_files
        = fetch_changed_files_between(project, &since_ref, None).await?;

    changed_workspaces_from_files(project, &since_ref, None, &changed_files).await
}

/// Map changed files to the workspaces containing them; the workspaces whose
/// dependency tree changed (because the lockfile did, or because of what a
/// workspace they depend on now declares) are added too.
async fn changed_workspaces_from_files(project: &Project, since_ref: &str, head: Option<&str>, changed_files: &BTreeSet<Path>) -> Result<BTreeMap<Ident, BTreeSet<Path>>, Error> {

    let mut changed_workspaces: BTreeMap<_, BTreeSet<_>>
        = BTreeMap::new();

    let lockfile_path
        = project.project_cwd.with_join_str(LOCKFILE_NAME);

    for file in changed_files {
        // Skip the lockfile itself - we handle it separately by comparing the dependency trees
        if file == &lockfile_path {
            continue;
        }

        let workspace
            = project.workspaces.iter()
                .filter(|w| w.path.contains(file))
                .max_by_key(|w| w.path.as_str().len());

        if let Some(workspace) = workspace {
            let entry
                = changed_workspaces.entry(workspace.name.clone())
                    .or_default();

            entry.insert(file.clone());
        }
    }

    for ident in find_workspaces_with_changed_tree(project, since_ref, head, changed_files).await? {
        changed_workspaces.entry(ident)
            .or_default()
            .insert(lockfile_path.clone());
    }

    Ok(changed_workspaces)
}

/// Compares the dependency tree of the base ref with the one of the head
/// ref (or of the working tree), and returns the workspaces for which it
/// isn't the same.
///
/// A dependency tree is entirely described by the lockfile and by the
/// manifests of the workspaces, so nothing has to be compared unless one of
/// them is part of the changed files. The lockfile doesn't store the
/// workspaces; what they used to depend on comes from git, just like the
/// base lockfile does.
async fn find_workspaces_with_changed_tree(project: &Project, since_ref: &str, head: Option<&str>, changed_files: &BTreeSet<Path>) -> Result<BTreeSet<Ident>, Error> {
    let lockfile_path
        = project.project_cwd.with_join_str(LOCKFILE_NAME);

    let lockfile_changed
        = changed_files.contains(&lockfile_path);

    let manifest_changed = project.workspaces.iter()
        .any(|workspace| changed_files.contains(&workspace.path.with_join_str(MANIFEST_NAME)));

    if !lockfile_changed && !manifest_changed {
        return Ok(BTreeSet::new());
    }

    let all_workspaces = || project.workspaces.iter()
        .map(|workspace| workspace.name.clone())
        .collect::<BTreeSet<_>>();

    // If we can't make sense of the lockfile from the working tree then
    // nothing else will; better to report it than to silently skip the
    // workspaces whose dependencies changed.
    let current_lockfile = match head {
        Some(head) => fetch_lockfile_at_ref(project, head).await?,
        None => project.lockfile_path().fs_exists().then(|| project.lockfile()).transpose()?,
    };

    let Some(current_lockfile) = current_lockfile else {
        // Without a lockfile there's no dependency tree we could describe.
        // That's nothing new for a project that never had one; if it just
        // got removed, all we know is that everything may have changed.
        return Ok(if lockfile_changed {all_workspaces()} else {BTreeSet::new()});
    };

    // A base we can't read (the lockfile may simply not have existed back
    // then) can't vouch for anything; reporting all the workspaces as
    // changed is the safe answer.
    let fetched_base_lockfile = match lockfile_changed {
        true => match fetch_lockfile_at_ref(project, since_ref).await {
            Ok(Some(lockfile)) => Some(lockfile),
            _ => return Ok(all_workspaces()),
        },

        // No need to ask git for a file we know to be the same
        false => None,
    };

    let base_lockfile
        = fetched_base_lockfile.as_ref().unwrap_or(&current_lockfile);

    // The manifests we have at hand are the ones from the working tree. With
    // a head ref they may not be the ones the head lockfile was generated
    // from, so we must look at what changed since then as well.
    let (base_manifests, current_manifests) = match head {
        Some(head) => {
            let changed_since_head
                = fetch_changed_files_between(project, head, None).await?;

            let changed_since_base = changed_files.iter()
                .chain(changed_since_head.iter())
                .cloned()
                .collect();

            let base_manifests
                = fetch_workspace_manifests_at_ref(project, since_ref, &changed_since_base).await?;
            let current_manifests
                = fetch_workspace_manifests_at_ref(project, head, &changed_since_head).await?;

            (base_manifests, current_manifests)
        },

        None => {
            let base_manifests
                = fetch_workspace_manifests_at_ref(project, since_ref, changed_files).await?;

            (base_manifests, WorkspaceManifests::working_tree())
        },
    };

    let base = TreeRevision {
        lockfile: base_lockfile,
        manifests: &base_manifests,
    };

    let current = TreeRevision {
        lockfile: &current_lockfile,
        manifests: &current_manifests,
    };

    Ok(find_changed_workspaces(project, base, current))
}

/// Fetches and parses the lockfile at a specific git ref. Returns `None`
/// when there's no lockfile there that we could compare anything against.
async fn fetch_lockfile_at_ref(project: &Project, git_ref: &str) -> Result<Option<Lockfile>, Error> {
    let result
        = ScriptEnvironment::new()?
            .with_cwd(project.project_cwd.clone())
            // The leading `./` makes the path relative to the cwd rather than
            // to the repository root
            .run_exec("git", ["show", &format!("{}:./{}", git_ref, LOCKFILE_NAME)])
            .await?;

    if !result.success() {
        return Ok(None);
    }

    let lockfile_content
        = result.stdout_text()?;

    if lockfile_content.is_empty() {
        return Ok(None);
    }

    // Legacy Berry lockfiles start with '#'
    if lockfile_content.starts_with('#') {
        return Ok(None);
    }

    let lockfile: Lockfile
        = JsonDocument::hydrate_from_str(&lockfile_content)
            .map_err(|e| Error::LockfileParseError(e))?;

    Ok(Some(lockfile))
}

/// Returns the manifests the workspaces of the project had at the given git
/// ref. `changed_files` must list every file that isn't the same in the
/// working tree as it is in that ref (untracked files included).
///
/// The manifest of a workspace is the one from the working tree unless git
/// says otherwise, which it can in two ways:
///
/// - the manifest is one of the changed files, in which case we read the
///   version from the ref (straight from the object database; nothing gets
///   checked out);
///
/// - the ref has no file at this path. That covers the workspaces that got
///   created or moved since then, but also the ones git doesn't track at
///   all (ignored manifests), whose changes it would never report. Those
///   are always considered changed.
///
/// Workspaces are matched by path and by name; a manifest that had another
/// name back then described another workspace. A folder that no manifest
/// declared as a workspace back then wasn't one either, even if it already
/// had the same manifest as today.
pub async fn fetch_workspace_manifests_at_ref(project: &Project, git_ref: &str, changed_files: &BTreeSet<Path>) -> Result<WorkspaceManifests, Error> {
    // A single listing is much cheaper than asking git about each manifest:
    // it would have to walk the trees leading to every single one of them.
    // The paths are relative to the cwd, and limited to what's inside it.
    let listing = ScriptEnvironment::new()?
        .with_cwd(project.project_cwd.clone())
        .run_exec("git", ["ls-tree", "-r", "-z", "--name-only", git_ref])
        .await?
        .ok()?
        .output();

    let manifest_suffix
        = format!("/{}", MANIFEST_NAME);

    let tracked_manifests = listing.stdout
        .split(|byte| *byte == 0)
        .filter(|path| *path == MANIFEST_NAME.as_bytes() || path.ends_with(manifest_suffix.as_bytes()))
        .collect::<HashSet<_>>();

    let mut overrides: BTreeMap<Ident, Option<Manifest>>
        = BTreeMap::new();

    let mut changed_workspaces
        = Vec::new();

    for workspace in project.package_json_workspaces() {
        let manifest_rel_path
            = workspace.rel_path.with_join_str(MANIFEST_NAME);

        // Git reads the object names we give it one per line
        let is_readable
            = tracked_manifests.contains(manifest_rel_path.as_str().as_bytes())
                && !manifest_rel_path.as_str().contains('\n');

        if !is_readable {
            overrides.insert(workspace.name.clone(), None);
        } else if changed_files.contains(&workspace.path.with_join_str(MANIFEST_NAME)) {
            changed_workspaces.push(workspace);
        }
    }

    if changed_workspaces.is_empty() {
        return Ok(WorkspaceManifests::with_overrides(overrides));
    }

    let object_names = changed_workspaces.iter().map(|workspace| {
        // The leading `./` makes the path relative to the cwd rather than
        // to the repository root
        format!("{}:./{}", git_ref, workspace.rel_path.with_join_str(MANIFEST_NAME).as_str())
    });

    let batch_stdout
        = run_git_batch(project, &["cat-file", "--batch"], object_names).await?;

    let mut remaining
        = batch_stdout.as_slice();

    for workspace in changed_workspaces {
        let manifest = read_batch_object(&mut remaining)
            .and_then(|content| parse_manifest_from_bytes(content).ok())
            .filter(|manifest| manifest.name.as_ref().is_none_or(|name| name == &workspace.name));

        overrides.insert(workspace.name.clone(), manifest);
    }

    let mut manifests
        = WorkspaceManifests::with_overrides(overrides);

    // The manifests are also what declares which folders are workspaces
    manifests.retain_declared_workspaces(project.workspace_set())?;

    Ok(manifests)
}

/// Runs a git command that reads object names from its standard input, one
/// per line, and returns what it printed.
async fn run_git_batch(project: &Project, args: &[&str], object_names: impl Iterator<Item = String>) -> Result<Vec<u8>, Error> {
    let mut stdin
        = String::new();

    for object_name in object_names {
        stdin.push_str(&object_name);
        stdin.push('\n');
    }

    let output = ScriptEnvironment::new()?
        .with_cwd(project.project_cwd.clone())
        .with_stdin(Some(stdin))
        .run_exec("git", args)
        .await?
        .ok()?
        .output();

    Ok(output.stdout)
}

/// Reads the next entry from the output of `git cat-file --batch`, which
/// are formatted as `<oid> <type> <size>\n<content>\n` (or as a single line
/// that doesn't end with a size when the object couldn't be found). The
/// cursor always moves past the entry; `None` is returned for anything that
/// isn't a blob.
fn read_batch_object<'a>(remaining: &mut &'a [u8]) -> Option<&'a [u8]> {
    let header_end = remaining.iter()
        .position(|byte| *byte == b'\n')?;

    let header
        = std::str::from_utf8(&remaining[..header_end]).ok()?;

    *remaining = &remaining[header_end + 1..];

    let mut fields
        = header.rsplitn(3, ' ');

    let size = fields.next()
        .and_then(|size| size.parse::<usize>().ok())?;

    let object_type
        = fields.next()?;

    if remaining.len() < size {
        *remaining = &[];
        return None;
    }

    let content
        = &remaining[..size];

    // The content is followed by a line feed that isn't part of it
    *remaining = &remaining[(size + 1).min(remaining.len())..];

    (object_type == "blob").then_some(content)
}

pub async fn fetch_changed_files(project: &Project, since: Option<&str>) -> Result<BTreeSet<Path>, Error> {
    let since = match since {
        Some(since) => since.to_string(),
        None => fetch_branch_base(project).await?,
    };

    fetch_changed_files_between(project, &since, None).await
}

/// Files changed between `base` and `head`. Without `head` the comparison
/// is made against the working tree (including untracked files); with a
/// `head` ref only the committed changes between the two refs are listed
/// (same as `TURBO_SCM_BASE`/`TURBO_SCM_HEAD`).
pub async fn fetch_changed_files_between(project: &Project, since: &str, head: Option<&str>) -> Result<BTreeSet<Path>, Error> {
    let since = since.to_string();

    if let Some(head) = head {
        let changed_files
            = fetch_path_listing(project, &["diff", "-z", "--name-only", "--relative", &since, head]).await?
                .into_iter()
                .collect::<BTreeSet<_>>();

        return Ok(changed_files);
    }

    // --relative makes git print the paths relative to the cwd (and skip
    // the changes located outside of it), which is exactly the project's
    // scope; without it a project in a subdirectory gets bogus paths.
    let local_stdout
        = fetch_path_listing(project, &["diff", "-z", "--name-only", "--relative", &since]).await?;

    let untracked_stdout
        = fetch_path_listing(project, &["ls-files", "-z", "--others", "--exclude-standard"]).await?;

    let changed_files
        = local_stdout.into_iter()
            .chain(untracked_stdout.into_iter())
            .collect::<BTreeSet<_>>();

    Ok(changed_files)
}

/// Run a git command listing paths relative to the project (it must be
/// given `-z`) and resolve them against the project root.
///
/// Without `-z` git quotes and escapes the paths containing non-ASCII
/// bytes, quotes, backslashes, or control characters (`core.quotepath`),
/// so they would never match a workspace; with it the paths are printed
/// verbatim, each one terminated by a NUL byte.
async fn fetch_path_listing(project: &Project, args: &[&str]) -> Result<Vec<Path>, Error> {
    let output = ScriptEnvironment::new()?
        .with_cwd(project.project_cwd.clone())
        .run_exec("git", args)
        .await?
        .ok()?
        .output();

    let paths
        = parse_nul_terminated_paths(&output.stdout).into_iter()
            .map(|path| project.project_cwd.with_join_str(path))
            .collect();

    Ok(paths)
}

/// Split the output of a git command run with `-z` into paths. Our `Path`
/// type can only represent UTF-8 strings, so the paths that aren't valid
/// UTF-8 are skipped (and logged) rather than failing the whole command or
/// being turned into paths that don't exist on disk.
fn parse_nul_terminated_paths(stdout: &[u8]) -> Vec<&str> {
    stdout.split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .filter_map(|record| match std::str::from_utf8(record) {
            Ok(path)
                => Some(path),

            Err(_) => {
                tracing::debug!(
                    target: "yarn::git",
                    path = %String::from_utf8_lossy(record),
                    "Skipping a path reported by git that isn't valid UTF-8",
                );

                None
            },
        })
        .collect()
}

/// Range of changes to consider for change detection.
#[derive(Debug, Clone, Default)]
pub struct ChangesetRange {
    /// Base ref; defaults to the merge base with `changesetBaseRefs`
    pub base: Option<String>,
    /// Head ref; defaults to the working tree (including uncommitted and untracked files)
    pub head: Option<String>,
}

impl ChangesetRange {
    /// Fill the unset bounds from `YARN_CHANGESET_BASE`/`YARN_CHANGESET_HEAD`
    /// (falling back to turbo's `TURBO_SCM_BASE`/`TURBO_SCM_HEAD` to ease
    /// migrations). Bounds set explicitly (`--since <ref>`, `--head <ref>`)
    /// take precedence.
    pub fn with_env_defaults(mut self) -> Self {
        let read = |names: [&str; 2]| names.iter()
            .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));

        if self.base.is_none() {
            self.base = read(["YARN_CHANGESET_BASE", "TURBO_SCM_BASE"]);
        }

        if self.head.is_none() {
            self.head = read(["YARN_CHANGESET_HEAD", "TURBO_SCM_HEAD"]);
        }

        self
    }
}

/// Changed workspaces in the given range. If any changed file matches the
/// `changesetGlobalFiles` setting, every workspace is considered changed
/// (turbo's `globalDependencies`).
pub async fn fetch_changed_workspaces_in_range(project: &Project, range: &ChangesetRange) -> Result<BTreeSet<Ident>, Error> {
    // Without an explicit base, compare against where the head ref (not
    // the current checkout) forked from the base branch
    let since_ref = match &range.base {
        Some(base) => base.clone(),
        None => fetch_branch_base_of(project, range.head.as_deref().unwrap_or("HEAD")).await?,
    };

    let mut changed_files
        = fetch_changed_files_between(project, &since_ref, range.head.as_deref()).await?;

    // Install artifacts don't make the root workspace itself change; the
    // lockfile is compared separately
    changed_files.retain(|file| !is_install_artifact(project, file));

    if touches_global_files(project, &changed_files) {
        return Ok(project.workspaces.iter().map(|w| w.name.clone()).collect());
    }

    let changed_workspaces
        = changed_workspaces_from_files(project, &since_ref, range.head.as_deref(), &changed_files).await?;

    Ok(changed_workspaces.into_keys().collect())
}

fn is_install_artifact(project: &Project, file: &Path) -> bool {
    let Some(rel_path) = file.forward_relative_to(&project.project_cwd) else {
        return false;
    };

    let rel_path
        = rel_path.as_str();

    rel_path == ".pnp.cjs"
        || rel_path == ".pnp.loader.mjs"
        || rel_path == ".yarn"
        || rel_path.starts_with(".yarn/")
}

fn touches_global_files(project: &Project, changed_files: &BTreeSet<Path>) -> bool {
    let patterns: Vec<zpm_utils::Glob>
        = project.config.settings.changeset_global_files.iter()
            .filter_map(|pattern| zpm_utils::Glob::parse(pattern.value.as_str()).ok())
            .collect();

    if patterns.is_empty() {
        return false;
    }

    changed_files.iter().any(|file| {
        let Some(rel_path) = file.forward_relative_to(&project.project_cwd) else {
            return false;
        };

        patterns.iter().any(|pattern| pattern.is_match(rel_path.as_str()))
    })
}

/// Workspaces affected by the changes in the range: the changed workspaces
/// (lockfile-aware, global files included) and, transitively, every
/// workspace depending on them. Equivalent to `turbo ls --affected`.
pub async fn fetch_affected_workspaces(project: &Project, range: &ChangesetRange) -> Result<BTreeSet<Ident>, Error> {
    let changed
        = fetch_changed_workspaces_in_range(project, range).await?;

    Ok(project.workspaces_with_dependents(&changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_batch_objects() {
        let mut remaining
            = b"1234 blob 5\nhello\nmissing:./a/package.json missing\n5678 tree 3\nabc\n9abc blob 2\n{}\n".as_slice();

        assert_eq!(read_batch_object(&mut remaining), Some(b"hello".as_slice()));
        assert_eq!(read_batch_object(&mut remaining), None);
        assert_eq!(read_batch_object(&mut remaining), None);
        assert_eq!(read_batch_object(&mut remaining), Some(b"{}".as_slice()));
        assert_eq!(read_batch_object(&mut remaining), None);
    }

    #[test]
    fn reads_batch_objects_containing_line_feeds() {
        let mut remaining
            = b"1234 blob 4\na\nb\n\n5678 blob 0\n\n9abc blob 1\nc\n".as_slice();

        assert_eq!(read_batch_object(&mut remaining), Some(b"a\nb\n".as_slice()));
        assert_eq!(read_batch_object(&mut remaining), Some(b"".as_slice()));
        assert_eq!(read_batch_object(&mut remaining), Some(b"c".as_slice()));
    }

    #[test]
    fn parses_nul_terminated_paths() {
        assert_eq!(
            parse_nul_terminated_paths(b"packages/a/package.json\0packages/b/index.js\0"),
            vec!["packages/a/package.json", "packages/b/index.js"],
        );
    }

    #[test]
    fn parses_empty_nul_terminated_output() {
        assert_eq!(parse_nul_terminated_paths(b""), Vec::<&str>::new());
    }

    #[test]
    fn parses_nul_terminated_paths_verbatim() {
        // Git quotes and escapes the non-ASCII bytes, quotes, backslashes,
        // and control characters unless `-z` is set
        assert_eq!(
            parse_nul_terminated_paths("packages/caf\u{e9}/package.json\0packages/with space/a.js\0packages/with\"quote/a.js\0packages/back\\slash/a.js\0packages/new\nline/a.js\0 leading-space.js\0".as_bytes()),
            vec!["packages/caf\u{e9}/package.json", "packages/with space/a.js", "packages/with\"quote/a.js", "packages/back\\slash/a.js", "packages/new\nline/a.js", " leading-space.js"],
        );
    }

    #[test]
    fn skips_non_utf8_paths() {
        assert_eq!(
            parse_nul_terminated_paths(b"packages/a/\xff.js\0packages/b/index.js\0"),
            vec!["packages/b/index.js"],
        );
    }
}
