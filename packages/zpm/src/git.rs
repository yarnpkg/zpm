use std::collections::BTreeMap;
use std::future::Future;
use std::sync::LazyLock;

use git_url_parse::GitUrl;
use regex::Regex;
use reqwest::Url;
use zpm_config::Setting;
use zpm_git::{GitRange, GitSource, GitTreeish};
use zpm_primitives::{AnonymousSemverRange, CargoGitSelector};
use zpm_utils::{repeat_until_ok, Path};
use zpm_utils::{FromFileString, ToFileString};

use crate::{
    approved_sources::check_approved_url,
    cargo,
    error::Error,
    github,
    http::HttpConfig,
    install::InstallContext,
    project::Project,
    script::ScriptEnvironment,
};

#[derive(Debug)]
pub enum GitOperation {
    Merge,
    Rebase,
}

impl GitOperation {
    pub fn true_theirs(&self) -> &str {
        match self {
            GitOperation::Merge => "--theirs",
            GitOperation::Rebase => "--ours",
        }
    }
}

pub async fn detect_git_operation(p: &Path) -> Result<Option<GitOperation>, Error> {
    let merge_head_check = ScriptEnvironment::new()?
        .with_cwd(p.clone())
        .run_exec("git", &["rev-parse", "-q", "--verify", "MERGE_HEAD"])
        .await?;

    if merge_head_check.success() {
        return Ok(Some(GitOperation::Merge));
    }

    let rebase_head_check = ScriptEnvironment::new()?
        .with_cwd(p.clone())
        .run_exec("git", &["rev-parse", "-q", "--verify", "REBASE_HEAD"])
        .await?;

    if rebase_head_check.success() {
        return Ok(Some(GitOperation::Rebase));
    }

    Ok(None)
}

static DIFF_PATH_NORMALIZER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/?(.*)/?$").unwrap());

pub async fn diff_folders(original: &Path, user: &Path) -> Result<String, Error> {
    let diff_command = ScriptEnvironment::new()?
        // These variables aim to ignore the global git config so we get predictable output
        // https://git-scm.com/docs/git#Documentation/git.txt-codeGITCONFIGNOSYSTEMcode
        .with_env_variable("GIT_CONFIG_NOSYSTEM", "1")
        .with_env_variable("HOME", "")
        .with_env_variable("XDG_CONFIG_HOME", "")
        .with_env_variable("USERPROFILE", "")

        .run_exec("git", &[
            "-c", "core.safecrlf=false",
            "diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--ignore-cr-at-eol",
            "--full-index",
            "--no-index",
            "--no-renames",
            "--text",
            // Git quotes the paths containing backslashes in its output, which
            // would prevent us from stripping them below
            &original.to_file_string(),
            &user.to_file_string()
        ])

        .await?
        .output();

    if !diff_command.stderr.is_empty() {
        return Err(Error::DiffFailed(String::from_utf8_lossy(&diff_command.stderr).into_owned()));
    }

    if diff_command.stdout.is_empty() {
        return Err(Error::EmptyDiff);
    }

    let diff
        = String::from_utf8(diff_command.stdout)?;

    let original_path_normalized
        = DIFF_PATH_NORMALIZER.replace(original.as_str(), "/$1/").to_string();
    let user_path_normalized
        = DIFF_PATH_NORMALIZER.replace(user.as_str(), "/$1/").to_string();

    let original_path_escaped
        = regex::escape(&original_path_normalized);
    let user_path_escaped
        = regex::escape(&user_path_normalized);

    let regex
        = Regex::new(format!("(a|b)({}|{})", original_path_escaped, user_path_escaped).as_str()).unwrap();

    let diff
        = regex.replace_all(&diff, "$1/").to_string();

    Ok(diff)
}

fn validate_repo_url(url: &str, config: &HttpConfig, approved_sources: &[Setting<String>]) -> Result<(), Error> {
    let git_url
        = GitUrl::parse(url)
            .map_err(|_| Error::InvalidGitUrl(url.to_owned()))?;

    check_approved_url(url, approved_sources)?;

    if let Some(host) = git_url.host {
        let host_url
            = format!("https://{}", host);
        let host_url = Url::parse(&host_url)
            .map_err(|_| Error::InvalidUrl(host_url.to_owned()))?;

        if !config.is_network_enabled(&host_url) {
            return Err(Error::NetworkDisabledError(host_url));
        }
    }

    Ok(())
}

async fn ls_remote(repo: &GitSource, config: &HttpConfig, approved_sources: &[Setting<String>]) -> Result<BTreeMap<String, String>, Error> {
    repeat_until_ok(repo.to_urls(), |url| async move {
        validate_repo_url(&url, config, approved_sources)?;

        let output = ScriptEnvironment::new()?
            .with_env(make_git_env())
            .run_exec("git", &["ls-remote", &url])
            .await?
            .ok()?
            .output();

        let output = String::from_utf8(output.stdout).unwrap();
        let mut refs = BTreeMap::new();

        for line in output.lines() {
            let mut parts = line.split_whitespace();
            let hash = parts.next().unwrap();
            let name = parts.next().unwrap();

            refs.insert(name.to_string(), hash.to_string());
        }

        Ok(refs)
    }).await
}

pub async fn resolve_git_treeish(git_range: &GitRange, config: &HttpConfig, approved_sources: &[Setting<String>]) -> Result<String, Error> {
    // Errors from `ls_remote` (unapproved repository, disabled network,
    // unreachable remote, ...) must be reported as-is; only the ref lookup
    // below is allowed to fall through to the next candidate.
    let refs
        = ls_remote(&git_range.repo, config, approved_sources).await?;

    resolve_treeish_from_refs(&refs, &git_range.treeish)
}

fn resolve_treeish_from_refs(refs: &BTreeMap<String, String>, treeish: &GitTreeish) -> Result<String, Error> {
    match treeish {
        GitTreeish::AnythingGoes(treeish) => {
            resolve_treeish_from_refs_stricter(refs, GitTreeish::Commit(treeish.clone()))
                .or_else(|_| resolve_treeish_from_refs_stricter(refs, GitTreeish::Tag(treeish.clone())))
                .or_else(|_| resolve_treeish_from_refs_stricter(refs, GitTreeish::Head(treeish.clone())))
                .map_err(|_| Error::InvalidGitSpecifier)
        },

        _ => {
            resolve_treeish_from_refs_stricter(refs, treeish.clone())
        },
    }
}

fn resolve_treeish_from_refs_stricter(refs: &BTreeMap<String, String>, treeish: GitTreeish) -> Result<String, Error> {
    match treeish {
        GitTreeish::AnythingGoes(_) => {
            unreachable!();
        },

        GitTreeish::Head(head) => {
            let ref_name = if head == "HEAD" {
                "HEAD".to_string()
            } else {
                format!("refs/heads/{}", head)
            };

            let head = refs.get(&ref_name)
                .ok_or(Error::InvalidGitBranch(head))?;

            Ok(head.to_string())
        }

        GitTreeish::Commit(commit) => {
            if commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit()) {
                Ok(commit)
            } else {
                Err(Error::InvalidGitCommit(commit))
            }
        }

        GitTreeish::Semver(tag) => {
            let mut candidates: Vec<(&String, zpm_semver::Version)> = refs.iter()
                .filter(|(k, _)| k.starts_with("refs/tags/") && !k.ends_with("^{}"))
                .filter_map(|(k, _)| zpm_semver::Version::from_file_string(&k[10..]).ok().map(|v| (k, v)))
                .filter(|(_, v)| tag.check(v))
                .collect();

            candidates.sort_by(|(_, v1), (_, v2)| {
                v2.cmp(v1)
            });

            if let Some((k, _)) = candidates.first() {
                Ok(k.to_string())
            } else {
                Err(Error::NoCandidatesFound(AnonymousSemverRange {
                    range: tag,
                }.into()))
            }
        }

        GitTreeish::Tag(tag) => {
            let ref_name = format!("refs/tags/{}", tag);

            let head = refs.get(&ref_name)
                .ok_or(Error::InvalidGitBranch(tag))?;

            Ok(head.to_string())
        }
    }
}

fn make_git_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();

    env.insert("GIT_TERMINAL_PROMPT".to_string(), "0".to_string());

    if let Err(std::env::VarError::NotPresent) = std::env::var("GIT_SSH_COMMAND") {
        let ssh = std::env::var("GIT_SSH").unwrap_or("ssh".to_string());
        let ssh_command = format!("{} -o BatchMode=yes", ssh);

        env.insert("GIT_SSH_COMMAND".to_string(), ssh_command);
    }

    env
}

/// Fails unless the repository can be reached, as far as the settings of
/// the project are concerned.
fn check_repository(project: &Project, source: &GitSource) -> Result<(), Error> {
    let approved_sources = &project.config.settings.approved_sources;
    let http_config = &project.http_client.config;

    // Validate that at least one of the source's canonical URLs is approved
    // (and reachable) before attempting any clone path. Without this, the
    // GitHub tarball fast-path in `download_into` would bypass
    // `approvedSources`. The git fetcher already checked the approval before
    // looking up the cache, but it doesn't check the network settings.
    let source_urls = source.to_urls();
    let mut last_validation_err: Option<Error> = None;
    let mut any_approved = false;
    for url in &source_urls {
        match validate_repo_url(url, http_config, approved_sources) {
            Ok(()) => { any_approved = true; break; }
            Err(err) => { last_validation_err = Some(err); }
        }
    }
    if !any_approved {
        return Err(last_validation_err.unwrap_or_else(|| {
            Error::UnapprovedSourceError(source_urls.first().cloned().unwrap_or_default())
        }));
    }

    Ok(())
}

pub async fn clone_repository(context: &InstallContext<'_>, source: &GitSource, commit: &str) -> Result<Path, Error> {
    let project = context.project
        .expect("The project is required for cloning repositories");

    let approved_sources = &project.config.settings.approved_sources;
    let http_config = &project.http_client.config;

    check_repository(project, source)?;

    let clone_dir
        = Path::temp_dir()?;

    if download_into(&source, commit, &clone_dir, &project.http_client).await?.is_some() {
        return Ok(clone_dir);
    }

    let _clone_permit
        = project.clone_limiter
            .acquire()
            .await
            .expect("The clone limiter semaphore should not be closed");

    git_clone_into(source, commit, &clone_dir, http_config, approved_sources).await?;
    Ok(clone_dir)
}

/// The files of a commit, as a tar archive having them all in a folder. It
/// comes from GitHub when it has the repository; `git archive` makes the same
/// one otherwise.
pub async fn archive_repository(context: &InstallContext<'_>, source: &GitSource, commit: &str) -> Result<Vec<u8>, Error> {
    let project = context.project
        .expect("The project is required for cloning repositories");

    check_repository(project, source)?;

    if let Some(archive) = github::download_archive(source, commit, &project.http_client).await? {
        return Ok(archive);
    }

    with_bare_clone(project, source, |clone_dir| async move {
        fetch_commit(&clone_dir, commit).await?;

        run_git(&clone_dir, &["archive", "--format=tar", "--prefix=repository/", commit]).await
    }).await
}

/// A repository that's in a folder of another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submodule {
    pub path: Path,
    pub source: GitSource,
    pub commit: String,
}

/// The submodules of a commit. The archives only have an empty folder for
/// them, so the repository has to be cloned to know what they are.
pub async fn list_submodules(context: &InstallContext<'_>, source: &GitSource, commit: &str) -> Result<Vec<Submodule>, Error> {
    let project = context.project
        .expect("The project is required for cloning repositories");

    check_repository(project, source)?;

    let (tree, config) = with_bare_clone(project, source, |clone_dir| async move {
        fetch_commit(&clone_dir, commit).await?;

        let tree
            = run_git(&clone_dir, &["ls-tree", "-r", "-z", "--full-tree", commit]).await?;

        // Git also fails when there's nothing to print
        let config
            = run_git(&clone_dir, &["config", "--null", "--blob", &format!("{commit}:.gitmodules"), "--get-regexp", r"^submodule\..*\.(path|url|update)$"]).await
                .unwrap_or_default();

        Ok((tree, config))
    }).await?;

    Ok(parse_submodules(source, &String::from_utf8_lossy(&tree), &String::from_utf8_lossy(&config)))
}

/// Matches the commits that a tree has with what `.gitmodules` says of their
/// folders. Like with Git, those it says nothing about aren't submodules.
fn parse_submodules(source: &GitSource, tree: &str, config: &str) -> Vec<Submodule> {
    let mut modules: BTreeMap<&str, BTreeMap<&str, &str>>
        = BTreeMap::new();

    for entry in config.split('\0') {
        let field = entry.split_once('\n')
            .and_then(|(key, value)| Some((key.strip_prefix("submodule.")?.rsplit_once('.')?, value)));

        if let Some(((name, key), value)) = field {
            modules.entry(name).or_default().insert(key, value);
        }
    }

    let base_url = source.to_urls().pop()
        .expect("Assertion failed: A repository should have a url");

    tree.split('\0')
        .filter_map(|entry| {
            let (commit, path)
                = entry.strip_prefix("160000 commit ")?.split_once('\t')?;

            let fields = modules.values()
                .find(|fields| fields.get("path").is_some_and(|value| value.trim_end_matches('/') == path))?;

            if fields.get("update") == Some(&"none") {
                return None;
            }

            let Ok(source)
                = GitSource::from_file_string(&resolve_submodule_url(&base_url, fields.get("url")?));

            Some(Submodule {
                path: Path::from_file_string(path).ok()?,
                source,
                commit: commit.to_string(),
            })
        })
        .collect()
}

/// The URLs of the submodules can be relative to the one of their repository.
fn resolve_submodule_url(base_url: &str, url: &str) -> String {
    if !url.starts_with("./") && !url.starts_with("../") {
        return url.to_string();
    }

    let mut base
        = base_url.trim_end_matches('/');
    let mut rest
        = url;

    loop {
        if let Some(next) = rest.strip_prefix("./") {
            rest = next;
        } else if let Some(next) = rest.strip_prefix("../") {
            rest = next;
            base = base.rsplit_once('/').map_or(base, |(parent, _)| parent);
        } else {
            return format!("{base}/{rest}");
        }
    }
}

/// The commit that a dependency of a crate is currently on.
pub async fn resolve_cargo_selector(context: &InstallContext<'_>, source: &GitSource, selector: &CargoGitSelector) -> Result<String, Error> {
    if let CargoGitSelector::Rev(rev) = selector {
        if cargo::git::is_full_commit(rev) {
            return Ok(rev.to_lowercase());
        }
    }

    let project = context.project
        .expect("The project is required for cloning repositories");

    let refs
        = ls_remote(source, &project.http_client.config, &project.config.settings.approved_sources).await?;

    if let Some(commit) = cargo::git::find_commit(&refs, selector)? {
        return Ok(commit);
    }

    // Only the repository itself knows about the other revisions, which are
    // abbreviated commits for the most part
    let CargoGitSelector::Rev(rev) = selector else {
        unreachable!("Assertion failed: The branches and the tags should be listed by the repository");
    };

    let commit = with_bare_clone(project, source, |clone_dir| async move {
        run_git(&clone_dir, &["rev-parse", "--verify", "--end-of-options", &format!("{rev}^{{commit}}")]).await
            .map_err(|_| Error::InvalidGitCommit(rev.clone()))
    }).await?;

    Ok(String::from_utf8_lossy(&commit).trim().to_string())
}

/// What a name that could be anything is in a repository, in the same order
/// as for the other git dependencies.
pub async fn identify_cargo_selector(context: &InstallContext<'_>, source: &GitSource, name: &str) -> Result<CargoGitSelector, Error> {
    if cargo::git::is_full_commit(name) {
        return Ok(CargoGitSelector::Rev(name.to_string()));
    }

    let project = context.project
        .expect("The project is required for cloning repositories");

    let refs
        = ls_remote(source, &project.http_client.config, &project.config.settings.approved_sources).await?;

    if refs.contains_key(&format!("refs/tags/{name}")) {
        return Ok(CargoGitSelector::Tag(name.to_string()));
    }

    if refs.contains_key(&format!("refs/heads/{name}")) {
        return Ok(CargoGitSelector::Branch(name.to_string()));
    }

    Ok(CargoGitSelector::Rev(name.to_string()))
}

/// Runs something on a clone of a repository, which is then removed.
async fn with_bare_clone<T, F: Future<Output = Result<T, Error>>>(project: &Project, source: &GitSource, callback: impl FnOnce(Path) -> F) -> Result<T, Error> {
    let clone_dir
        = Path::temp_dir()?;

    let _clone_permit
        = project.clone_limiter
            .acquire()
            .await
            .expect("The clone limiter semaphore should not be closed");

    let result = match git_clone(source, &["--bare"], &clone_dir, &project.http_client.config, &project.config.settings.approved_sources).await {
        Ok(()) => callback(clone_dir.clone()).await,
        Err(err) => Err(err),
    };

    // It's a temporary folder; failing to remove it isn't worth an error
    let _ = clone_dir.fs_rm();

    result
}

/// Makes sure that a clone has a commit, which may not be in any of the
/// branches.
async fn fetch_commit(clone_dir: &Path, commit: &str) -> Result<(), Error> {
    let has_commit
        = run_git(clone_dir, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).await.is_ok();

    if !has_commit {
        run_git(clone_dir, &["fetch", "origin", commit]).await?;
    }

    Ok(())
}

async fn run_git(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, Error> {
    let output = ScriptEnvironment::new()?
        .with_cwd(cwd.clone())
        .with_env(make_git_env())
        .run_exec("git", args)
        .await?
        .ok()?
        .output();

    Ok(output.stdout)
}

async fn download_into(source: &GitSource, commit: &str, download_dir: &Path, http_client: &std::sync::Arc<crate::http::HttpClient>) -> Result<Option<()>, Error> {
    if github::download_into(source, commit, download_dir, http_client).await?.is_some() {
        return Ok(Some(()));
    }

    Ok(None)
}

async fn git_clone_into(source: &GitSource, commit: &str, clone_dir: &Path, config: &HttpConfig, approved_sources: &[Setting<String>]) -> Result<(), Error> {
    git_clone(source, &[], clone_dir, config, approved_sources).await?;
    run_git(clone_dir, &["checkout", commit]).await?;

    Ok(())
}

async fn git_clone(source: &GitSource, options: &[&str], clone_dir: &Path, config: &HttpConfig, approved_sources: &[Setting<String>]) -> Result<(), Error> {
    repeat_until_ok(source.to_urls(), |clone_url| async move {
        validate_repo_url(&clone_url, config, approved_sources)?;

        let clone_path
            = clone_dir.to_native_string();

        let args = ["clone", "-c", "core.autocrlf=false"].into_iter()
            .chain(options.iter().copied())
            .chain(["--", clone_url.as_str(), clone_path.as_str()])
            .collect::<Vec<_>>();

        ScriptEnvironment::new()?
            .with_env(make_git_env())
            .run_exec("git", &args)
            .await?
            .ok()?;

        Ok::<(), Error>(())
    }).await
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    const COMMIT_HASH: &str = "b3562c2798507869edb767da869cd7b85487726d";
    const TAG_HASH: &str = "6e923f7d98a0afbe5b9c7db9d0f0029c1936746c";
    const HEAD_HASH: &str = "4bcc600d20e3a53ea27fa52c4d1fc49cc2d0eabb";

    fn refs() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("HEAD".to_string(), HEAD_HASH.to_string()),
            ("refs/heads/main".to_string(), HEAD_HASH.to_string()),
            ("refs/tags/v1.0.1".to_string(), TAG_HASH.to_string()),
        ])
    }

    #[test]
    fn resolves_anything_goes_as_a_commit() {
        let result
            = resolve_treeish_from_refs(&refs(), &GitTreeish::AnythingGoes(COMMIT_HASH.to_string()));

        assert_eq!(result.unwrap(), COMMIT_HASH);
    }

    #[test]
    fn resolves_anything_goes_as_a_tag() {
        let result
            = resolve_treeish_from_refs(&refs(), &GitTreeish::AnythingGoes("v1.0.1".to_string()));

        assert_eq!(result.unwrap(), TAG_HASH);
    }

    #[test]
    fn resolves_anything_goes_as_a_head() {
        let result
            = resolve_treeish_from_refs(&refs(), &GitTreeish::AnythingGoes("main".to_string()));

        assert_eq!(result.unwrap(), HEAD_HASH);
    }

    #[test]
    fn reports_unknown_anything_goes_as_an_invalid_specifier() {
        let result
            = resolve_treeish_from_refs(&refs(), &GitTreeish::AnythingGoes("does-not-exist".to_string()));

        assert!(matches!(result, Err(Error::InvalidGitSpecifier)));
    }

    #[test]
    fn reports_strict_treeish_errors_as_is() {
        let result
            = resolve_treeish_from_refs(&refs(), &GitTreeish::Head("does-not-exist".to_string()));

        assert!(matches!(result, Err(Error::InvalidGitBranch(branch)) if branch == "does-not-exist"));
    }

    #[test]
    fn it_should_find_the_submodules() {
        let tree = [
            format!("100644 blob {COMMIT_HASH}\t.gitmodules"),
            format!("160000 commit {COMMIT_HASH}\tsys/zstd"),
            format!("160000 commit {TAG_HASH}\tdocs/my theme"),
            format!("160000 commit {HEAD_HASH}\tunknown"),
            format!("160000 commit {HEAD_HASH}\tskipped"),
        ].join("\0");

        let config = [
            "submodule.zstd.path\nsys/zstd",
            "submodule.zstd.url\n../zstd.git",
            "submodule.docs/v1.0.path\ndocs/my theme/",
            "submodule.docs/v1.0.url\nssh://git@example.org/theme",
            "submodule.skipped.path\nskipped",
            "submodule.skipped.url\nhttps://example.org/skipped",
            "submodule.skipped.update\nnone",
            "submodule.removed.path\nremoved",
            "submodule.removed.url\nhttps://example.org/removed",
            "",
        ].join("\0");

        let source
            = GitSource::GitHub {owner: "foo".to_string(), repository: "bar".to_string()};

        assert_eq!(parse_submodules(&source, &tree, &config), vec![Submodule {
            path: Path::from_file_string("sys/zstd").unwrap(),
            source: GitSource::GitHub {owner: "foo".to_string(), repository: "zstd".to_string()},
            commit: COMMIT_HASH.to_string(),
        }, Submodule {
            path: Path::from_file_string("docs/my theme").unwrap(),
            source: GitSource::Url("ssh://git@example.org/theme".to_string()),
            commit: TAG_HASH.to_string(),
        }]);
    }

    #[rstest]
    #[case("https://example.org/foo/bar.git", "https://example.com/baz", "https://example.com/baz")]
    #[case("https://example.org/foo/bar.git", "../baz.git", "https://example.org/foo/baz.git")]
    #[case("https://example.org/foo/bar/", "../../qux/baz", "https://example.org/qux/baz")]
    #[case("https://example.org/foo/bar", "./baz", "https://example.org/foo/bar/baz")]
    fn it_should_resolve_the_urls_of_the_submodules(#[case] base_url: &str, #[case] url: &str, #[case] expected: &str) {
        assert_eq!(resolve_submodule_url(base_url, url), expected);
    }
}
