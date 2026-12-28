//! The crates of git repositories.
//!
//! A crate of a repository is known by its name, wherever its folder is. It
//! gets installed on its own, without the rest of the repository: its
//! manifest is made to stand on its own first (cf `normalize`), and the other
//! crates it depends on by path come from the same repository, at the same
//! commit.
//!
//! The repositories are always cloned, rather than downloaded as archives:
//! those don't have the submodules, and leave out what the `.gitattributes`
//! say, whereas Cargo has them all.

use std::{collections::{BTreeMap, BTreeSet, VecDeque}, future::Future, sync::{Arc, Mutex}};

use itertools::Itertools;
use reqwest::Url;
use tokio::sync::OnceCell;
use toml_edit::DocumentMut;
use zpm_formats::Entry;
use zpm_git::GitSource;
use zpm_primitives::{CargoGitReference, CargoGitRevision, CargoGitSource, CargoVersion, Ident};
use zpm_utils::{Path, ToFileString, UnwrapInfallible, FromFileString, metadata_is_executable};

use crate::{
    approved_sources::{check_approved_git_source, check_approved_url},
    cargo::{
        manifest::{CARGO_MANIFEST_NAME, read_standalone_crate},
        normalize::{WorkspaceRoot, dependency_tables, find_table, normalize_manifest},
    },
    error::Error,
    git::make_git_env,
    install::InstallContext,
    project::Project,
    script::ScriptEnvironment,
};

/// Values computed at most once, however many need them at the same time.
struct Memo<K, V> {
    values: Mutex<BTreeMap<K, Arc<OnceCell<Arc<V>>>>>,
}

impl<K, V> Default for Memo<K, V> {
    fn default() -> Self {
        Self {values: Mutex::new(BTreeMap::new())}
    }
}

impl<K: Ord, V> Memo<K, V> {
    async fn get<F: Future<Output = Result<V, Error>>>(&self, key: K, compute: impl FnOnce() -> F) -> Result<Arc<V>, Error> {
        let cell = self.values.lock().unwrap()
            .entry(key)
            .or_default()
            .clone();

        let value = cell
            .get_or_try_init(|| async { compute().await.map(Arc::new) })
            .await?;

        Ok(value.clone())
    }
}

/// What a command got from the repositories.
#[derive(Default)]
pub struct CargoRepositories {
    /// The references of each repository, by URL.
    references: Memo<String, BTreeMap<String, String>>,

    /// The content of the repositories, by URL (in its canonical form) and
    /// commit.
    checkouts: Memo<(String, String), Checkout>,

    /// The manifests that got read from the cache.
    manifests: Memo<(Ident, CargoGitReference), String>,
}

pub struct RepositoryCrate {
    pub name: String,
    pub version: CargoVersion,

    /// Its manifest, once it stands on its own.
    pub manifest: String,

    /// The folder it's in.
    path: Path,
}

struct TemporaryFolder(Path);

impl Drop for TemporaryFolder {
    fn drop(&mut self) {
        let _ = self.0.fs_rm();
    }
}

/// The content of a repository at one of its commits.
pub struct Checkout {
    folder: TemporaryFolder,

    pub crates: Vec<RepositoryCrate>,

    /// What's wrong with the manifests of the other crates, by name.
    invalid_crates: BTreeMap<String, String>,
}

impl Checkout {
    /// The crates having the given name, or why there aren't any.
    pub fn find_crates(&self, source: &CargoGitSource, name: &Ident) -> Result<Vec<&RepositoryCrate>, Error> {
        let crates = self.crates.iter()
            .filter(|krate| krate.name == name.as_str())
            .collect::<Vec<_>>();

        if !crates.is_empty() {
            return Ok(crates);
        }

        let reason = match self.invalid_crates.get(name.as_str()) {
            Some(reason) => format!("its manifest is invalid ({})", reason),
            None => format!("it has {}", match self.crates.is_empty() {
                true => "no crates".to_string(),
                false => self.crates.iter().map(|krate| krate.name.as_str()).sorted().dedup().join(", "),
            }),
        };

        Err(Error::RepositoryCrateNotFound(name.to_file_string(), source.url().to_string(), reason))
    }

    pub fn find_crate(&self, source: &CargoGitSource, name: &Ident, version: &CargoVersion) -> Result<&RepositoryCrate, Error> {
        self.find_crates(source, name)?.into_iter()
            .find(|krate| &krate.version == version)
            .ok_or_else(|| Error::RepositoryCrateNotFound(name.to_file_string(), source.url().to_string(), format!("it isn't in version {}", version.to_file_string())))
    }

    /// The files of a crate, by their path in its folder.
    pub fn pack_crate(&self, krate: &RepositoryCrate) -> Result<Vec<Entry<'static>>, Error> {
        let mut entries
            = Vec::new();

        let folder
            = self.folder.0.with_join(&krate.path).fs_canonicalize()?;

        collect_files(&self.folder.0, &folder, &Path::new(), &mut vec![], &mut entries)?;

        let manifest_path
            = Path::from_file_string(CARGO_MANIFEST_NAME)?;

        entries.retain(|entry| entry.name != manifest_path);
        entries.push(Entry::new_file(manifest_path, krate.manifest.clone().into_bytes().into()));

        Ok(entries)
    }
}

/// Collects the files of a folder. The symlinks stand for what they lead to,
/// as archives don't have any; nothing is read out of the repository.
fn collect_files(root: &Path, folder: &Path, rel_path: &Path, parents: &mut Vec<Path>, entries: &mut Vec<Entry<'static>>) -> Result<(), Error> {
    if parents.contains(folder) {
        return Ok(());
    }

    parents.push(folder.clone());

    for entry in folder.fs_read_dir()? {
        let name
            = entry?.file_name().to_string_lossy().to_string();

        if name == ".git" {
            continue;
        }

        // Broken symlinks have nothing to stand for
        let Ok(path) = folder.with_join_str(&name).fs_canonicalize() else {
            continue;
        };

        let is_ignored = !root.contains(&path)
            || path.contains(folder)
            || path.segments().any(|segment| segment == ".git");

        if is_ignored {
            continue;
        }

        let entry_path
            = rel_path.with_join_str(&name);

        if path.fs_is_dir() {
            collect_files(root, &path, &entry_path, parents, entries)?;
            continue;
        }

        let mut entry
            = Entry::new_file(entry_path, path.fs_read()?.into());

        if metadata_is_executable(&path.fs_metadata()?) {
            entry.mode = 0o755;
        }

        entries.push(entry);
    }

    parents.pop();

    Ok(())
}

// ---------------------------------------------------------------------------
// The crates of a repository
// ---------------------------------------------------------------------------

/// Reads the crates of a repository, looking for them where Cargo does. The
/// repositories may have invalid manifests (as tests, typically), which only
/// matter if something needs their crate.
fn read_checkout(folder: TemporaryFolder) -> Result<Checkout, Error> {
    let documents
        = read_manifests(&folder.0)?;

    let mut checkout = Checkout {
        folder,
        crates: Vec::new(),
        invalid_crates: BTreeMap::new(),
    };

    for (path, document) in &documents {
        let Some(name) = document.get("package").and_then(|package| package.get("name")?.as_str()) else {
            continue;
        };

        let workspace = find_workspace_root(&documents, path)
            .map(|path| WorkspaceRoot {document: &documents[path], path});

        let read = normalize_manifest(document, path, workspace.as_ref())
            .and_then(|manifest| {
                let version = read_standalone_crate(&path.with_join_str(CARGO_MANIFEST_NAME), &manifest)
                    .map_err(|err| err.to_string())?
                    .package.version;

                Ok(RepositoryCrate {name: name.to_string(), version, manifest, path: path.clone()})
            });

        match read {
            // The first one wins, as for Cargo
            Ok(krate) if checkout.crates.iter().any(|existing| existing.name == krate.name && existing.version == krate.version) => {},

            Ok(krate) => {
                checkout.crates.push(krate);
            },

            Err(reason) => {
                checkout.invalid_crates.insert(name.to_string(), reason);
            },
        }
    }

    Ok(checkout)
}

/// The manifests of a repository, by the folder they're in. The ones of the
/// submodules don't count, unless a crate depends on them.
fn read_manifests(root: &Path) -> Result<BTreeMap<Path, DocumentMut>, Error> {
    let mut documents
        = BTreeMap::new();
    let mut seen
        = BTreeSet::new();
    let mut queue
        = VecDeque::from([Path::new()]);

    while let Some(rel_path) = queue.pop_front() {
        let folder
            = root.with_join(&rel_path);

        let is_inside = folder.fs_canonicalize()
            .is_ok_and(|folder| root.contains(&folder) && folder.fs_is_dir());

        if !is_inside || !seen.insert(rel_path.clone()) {
            continue;
        }

        let manifest_path
            = folder.with_join_str(CARGO_MANIFEST_NAME);

        let document = manifest_path.fs_canonicalize().ok()
            .filter(|path| root.contains(path) && path.fs_is_file())
            .and_then(|path| path.fs_read_text().ok())
            .and_then(|text| text.parse::<DocumentMut>().ok());

        let has_manifest
            = manifest_path.fs_exists();

        if let Some(document) = document {
            queue.extend(find_path_dependencies(&document, &rel_path));
            documents.insert(rel_path.clone(), document);
        }

        for entry in folder.fs_read_dir()? {
            let entry
                = entry?;
            let name
                = entry.file_name().to_string_lossy().to_string();

            let is_skipped = name.starts_with('.')
                || (name == "target" && has_manifest)
                || !entry.file_type()?.is_dir()
                || folder.with_join_str(&name).with_join_str(".git").fs_exists();

            if !is_skipped {
                queue.push_back(rel_path.with_join_str(&name));
            }
        }
    }

    Ok(documents)
}

/// The folders of the crates a manifest names.
fn find_path_dependencies(document: &DocumentMut, rel_path: &Path) -> Vec<Path> {
    let mut tables
        = dependency_tables(document);

    tables.push(vec!["workspace".to_string(), "dependencies".to_string()]);

    tables.iter()
        .filter_map(|path| find_table(document, path))
        .flat_map(|table| table.iter())
        .filter_map(|(_, item)| item.get("path")?.as_str())
        .map(|path| rel_path.with_join_str(path.trim_end_matches('/')))
        .collect()
}

/// The folder of the root of the workspace a crate is in: the one it names,
/// or else the closest of its parents having a workspace that doesn't
/// exclude it.
fn find_workspace_root<'a>(documents: &'a BTreeMap<Path, DocumentMut>, crate_path: &Path) -> Option<&'a Path> {
    let named_path = documents.get(crate_path)
        .and_then(|document| document.get("package")?.get("workspace")?.as_str());

    if let Some(named_path) = named_path {
        return documents.get_key_value(&crate_path.with_join_str(named_path.trim_end_matches('/')))
            .map(|(path, _)| path);
    }

    documents.iter()
        .filter(|(path, document)| document.contains_key("workspace") && (path.is_empty() || path.contains(crate_path)))
        .filter(|(path, document)| {
            let excluded_paths = document.get("workspace")
                .and_then(|workspace| workspace.get("exclude")?.as_array());

            !excluded_paths.into_iter().flatten()
                .filter_map(|excluded_path| excluded_path.as_str())
                .any(|excluded_path| path.with_join_str(excluded_path.trim_end_matches('/')).contains(crate_path))
        })
        .max_by_key(|(path, _)| path.segments().count())
        .map(|(path, _)| path)
}

// ---------------------------------------------------------------------------
// Git
// ---------------------------------------------------------------------------

fn get_project<'a>(context: &InstallContext<'a>) -> &'a Project {
    context.project
        .expect("The project is required for fetching repositories")
}

/// Makes sure that the project approved a repository, whichever way it's
/// written. Whatever is already in the cache or in the lockfile must be as
/// well.
pub fn check_approved_source(project: &Project, source: &CargoGitSource) -> Result<(), Error> {
    check_approved_repository(project, source.url())
}

fn check_approved_repository(project: &Project, url: &str) -> Result<(), Error> {
    let approved_sources
        = &project.config.settings.approved_sources;

    check_approved_url(url, approved_sources).or_else(|err| {
        let git_source
            = GitSource::from_file_string(url).unwrap_infallible();

        check_approved_git_source(&git_source, approved_sources).map_err(|_| err)
    })
}

/// Same as `check_approved_source`, along with whether the settings let us
/// use the network.
fn check_reachable_repository(project: &Project, url: &str) -> Result<(), Error> {
    check_approved_repository(project, url)?;

    let host_url = Url::parse(url).ok()
        .and_then(|url| Url::parse(&format!("https://{}", url.host_str()?)).ok());

    match host_url {
        Some(host_url) if !project.http_client.config.is_network_enabled(&host_url) => Err(Error::NetworkDisabledError(host_url)),
        _ => Ok(()),
    }
}

/// Runs git in a folder, and returns what it prints.
async fn run_git(folder: &Path, args: &[&str]) -> Result<String, Error> {
    let mut environment = ScriptEnvironment::new()?
        .with_cwd(folder.clone())
        .with_env(make_git_env())
        // Cargo doesn't know about them; the files would depend on whether
        // they're installed
        .with_env_variable("GIT_LFS_SKIP_SMUDGE", "1");

    // Git would use the repository of the project instead, when it's what
    // runs us (through a hook)
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR", "GIT_PREFIX"] {
        environment = environment.delete_env_variable(name);
    }

    let output = environment
        .run_exec("git", args)
        .await?
        .ok()?
        .output();

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn is_full_commit(revision: &str) -> bool {
    matches!(revision.len(), 40 | 64) && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The references of a repository. The annotated tags come twice: once for
/// themselves, and once (`^{}`) for the commit they're on.
async fn list_references(context: &InstallContext<'_>, source: &CargoGitSource) -> Result<Arc<BTreeMap<String, String>>, Error> {
    let project
        = get_project(context);

    check_reachable_repository(project, source.url())?;

    context.cargo_repositories.references.get(source.url().to_string(), || async {
        let output
            = run_git(&project.project_cwd, &["ls-remote", "--", source.url()]).await?;

        Ok(output.lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(commit, name)| (name.to_string(), commit.to_string()))
            .collect())
    }).await
}

fn find_reference(references: &BTreeMap<String, String>, name: &str) -> Option<String> {
    references.get(&format!("{}^{{}}", name))
        .or_else(|| references.get(name))
        .cloned()
}

/// The commit a source currently leads to.
pub async fn resolve_commit(context: &InstallContext<'_>, source: &CargoGitSource) -> Result<String, Error> {
    let not_found
        = |name: &str| Error::GitRevisionNotFound(source.url().to_string(), name.to_string());

    match source.revision() {
        CargoGitRevision::DefaultBranch => {
            find_reference(&*list_references(context, source).await?, "HEAD")
                .ok_or_else(|| not_found("HEAD"))
        },

        CargoGitRevision::Branch(branch) => {
            find_reference(&*list_references(context, source).await?, &format!("refs/heads/{}", branch))
                .ok_or_else(|| not_found(branch))
        },

        CargoGitRevision::Tag(tag) => {
            find_reference(&*list_references(context, source).await?, &format!("refs/tags/{}", tag))
                .ok_or_else(|| not_found(tag))
        },

        CargoGitRevision::Rev(revision) if is_full_commit(revision) => {
            check_approved_source(get_project(context), source)?;
            Ok(revision.to_lowercase())
        },

        CargoGitRevision::Rev(revision) => {
            let references
                = list_references(context, source).await?;

            let reference = match revision.starts_with("refs/") {
                true => find_reference(&references, revision),
                false => find_reference(&references, &format!("refs/tags/{}", revision)),
            };

            if let Some(commit) = reference {
                return Ok(commit);
            }

            let is_abbreviated
                = revision.len() >= 4 && revision.bytes().all(|byte| byte.is_ascii_hexdigit());

            if !is_abbreviated {
                return Err(not_found(revision));
            }

            // Only the repository itself knows about its commits
            let folder
                = TemporaryFolder(Path::temp_dir()?);

            let _permit
                = get_project(context).clone_limiter.acquire().await
                    .expect("The clone limiter semaphore should not be closed");

            init_repository(&folder.0, source).await?;
            fetch_everything(&folder.0).await?;

            let commit = run_git(&folder.0, &["rev-parse", "--verify", "--quiet", &format!("{}^{{commit}}", revision)]).await
                .map_err(|_| not_found(revision))?;

            Ok(commit.trim().to_string())
        },
    }
}

/// What a name that may be anything stands for in a repository.
pub async fn identify_revision(context: &InstallContext<'_>, source: &CargoGitSource, name: &str) -> Result<CargoGitRevision, Error> {
    if is_full_commit(name) {
        return Ok(CargoGitRevision::Rev(name.to_string()));
    }

    let references
        = list_references(context, source).await?;

    if references.contains_key(&format!("refs/heads/{}", name)) {
        return Ok(CargoGitRevision::Branch(name.to_string()));
    }

    if references.contains_key(&format!("refs/tags/{}", name)) {
        return Ok(CargoGitRevision::Tag(name.to_string()));
    }

    Ok(CargoGitRevision::Rev(name.to_string()))
}

async fn init_repository(folder: &Path, source: &CargoGitSource) -> Result<(), Error> {
    // The templates of the user can have hooks
    run_git(folder, &["init", "--quiet", "--template="]).await?;
    run_git(folder, &["config", "core.autocrlf", "false"]).await?;
    run_git(folder, &["remote", "add", "origin", source.url()]).await?;

    Ok(())
}

async fn fetch_everything(folder: &Path) -> Result<(), Error> {
    run_git(folder, &["fetch", "--quiet", "origin", "+refs/heads/*:refs/remotes/origin/*", "+refs/tags/*:refs/tags/*"]).await?;

    Ok(())
}

/// Fetches the submodules, and theirs. They can come from anywhere, so they
/// have to be approved as well.
async fn checkout_submodules(project: &Project, root: &Path) -> Result<(), Error> {
    let mut queue
        = vec![root.clone()];

    while let Some(folder) = queue.pop() {
        if !folder.with_join_str(".gitmodules").fs_is_file() {
            continue;
        }

        run_git(&folder, &["submodule", "--quiet", "init"]).await?;

        // Those that aren't in the repository anymore don't have any URL
        let config
            = run_git(&folder, &["config", "--null", "--get-regexp", r"^submodule\..*\.url$"]).await
                .unwrap_or_default();

        for url in config.split('\0').filter_map(|entry| Some(entry.split_once('\n')?.1)) {
            check_reachable_repository(project, url)?;
        }

        let update
            = ["submodule", "--quiet", "update"];

        if run_git(&folder, &[&update[..], &["--depth=1"]].concat()).await.is_err() {
            run_git(&folder, &update).await?;
        }

        let paths
            = run_git(&folder, &["config", "--null", "--file", ".gitmodules", "--get-regexp", r"^submodule\..*\.path$"]).await
                .unwrap_or_default();

        let nested_folders = paths.split('\0')
            .filter_map(|entry| Some(entry.split_once('\n')?.1))
            .filter_map(|path| folder.with_join_str(path).fs_canonicalize().ok())
            .filter(|path| path != &folder && folder.contains(path));

        queue.extend(nested_folders);
    }

    Ok(())
}

/// The content of a repository at the given commit.
pub async fn checkout(context: &InstallContext<'_>, source: &CargoGitSource, commit: &str) -> Result<Arc<Checkout>, Error> {
    let project
        = get_project(context);

    check_approved_source(project, source)?;

    // The lockfile may have anything there, such as an option of git
    if !is_full_commit(commit) {
        return Err(Error::InvalidGitCommit(commit.to_string()));
    }

    let key
        = (source.canonical().url().to_string(), commit.to_string());

    context.cargo_repositories.checkouts.get(key, || async {
        check_reachable_repository(project, source.url())?;

        let _permit
            = project.clone_limiter.acquire().await
                .expect("The clone limiter semaphore should not be closed");

        let folder
            = TemporaryFolder(Path::temp_dir()?.fs_canonicalize()?);

        init_repository(&folder.0, source).await?;

        // Not all the servers give a commit on its own
        if run_git(&folder.0, &["fetch", "--quiet", "--depth=1", "origin", commit]).await.is_err() {
            fetch_everything(&folder.0).await?;

            // Those of the pull requests aren't on any branch
            if let CargoGitRevision::Rev(revision) = source.revision() {
                if revision.starts_with("refs/") {
                    run_git(&folder.0, &["fetch", "--quiet", "origin", revision]).await?;
                }
            }
        }

        run_git(&folder.0, &["checkout", "--quiet", "--detach", commit]).await?;

        checkout_submodules(project, &folder.0).await?;

        tokio::task::spawn_blocking(move || read_checkout(folder)).await?
    }).await
}

/// The manifest of a crate of a repository, as it's installed. It's read
/// from the cache when the crate is there.
pub async fn read_manifest(context: &InstallContext<'_>, name: &Ident, reference: &CargoGitReference) -> Result<Arc<String>, Error> {
    check_approved_source(get_project(context), &reference.source)?;

    context.cargo_repositories.manifests.get((name.clone(), reference.clone()), || async {
        if !context.refresh_lockfile && !context.check_checksums {
            if let Some(manifest) = read_cached_manifest(context, name, reference)? {
                return Ok(manifest);
            }
        }

        let checkout
            = checkout(context, &reference.source, &reference.commit).await?;

        Ok(checkout.find_crate(&reference.source, name, &reference.version)?.manifest.clone())
    }).await
}

fn read_cached_manifest(context: &InstallContext<'_>, name: &Ident, reference: &CargoGitReference) -> Result<Option<String>, Error> {
    let Some(package_cache) = context.package_cache else {
        return Ok(None);
    };

    let locator
        = zpm_primitives::Locator::new(name.clone(), reference.clone().into());

    let Some(cache_entry) = package_cache.check_cache_entry(locator, ".zip")? else {
        return Ok(None);
    };

    let archive
        = cache_entry.path.fs_read()?;

    let manifest = zpm_formats::zip::find_entry_from_zip(&archive, |path| path.as_str() == CARGO_MANIFEST_NAME)?
        .map(|entry| String::from_utf8_lossy(&entry.data).into_owned());

    Ok(manifest)
}

// ---------------------------------------------------------------------------
// The sources of an island
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct IslandGitSource {
    source: CargoGitSource,
    commit: Arc<OnceCell<String>>,
}

/// The repositories an island gets crates from, by the canonical form of
/// their source. The crates coming from the same source all have the same
/// commit, and the island writes its URL a single way: the one of the first
/// crate of the project naming it, as Cargo does.
#[derive(Clone, Debug, Default)]
pub struct IslandGitSources {
    sources: Arc<Mutex<BTreeMap<CargoGitSource, IslandGitSource>>>,
}

impl IslandGitSources {
    fn register(&self, source: &CargoGitSource) -> IslandGitSource {
        self.sources.lock().unwrap()
            .entry(source.canonical())
            .or_insert_with(|| IslandGitSource {source: source.clone(), commit: Arc::default()})
            .clone()
    }

    /// The source, the way the island writes it.
    pub fn spell(&self, source: &CargoGitSource) -> CargoGitSource {
        self.register(source).source
    }

    /// Has a source stay on a commit. Returns the way the island writes the
    /// source, or none if it's already on another commit.
    pub fn lock(&self, source: &CargoGitSource, commit: &str) -> Option<CargoGitSource> {
        let registered
            = self.register(source);

        let _ = registered.commit.set(commit.to_string());

        (registered.commit.get().map(|commit| commit.as_str()) == Some(commit))
            .then_some(registered.source)
    }

    /// The commit the crates of a source come from.
    pub async fn commit(&self, context: &InstallContext<'_>, source: &CargoGitSource) -> Result<String, Error> {
        self.register(source).commit
            .get_or_try_init(|| resolve_commit(context, source)).await
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn read(files: &[(&str, &str)]) -> Checkout {
        let root
            = Path::temp_dir().unwrap().fs_canonicalize().unwrap();

        for (path, content) in files {
            root.with_join_str(path)
                .fs_create_parent().unwrap()
                .fs_write(content).unwrap();
        }

        read_checkout(TemporaryFolder(root)).unwrap()
    }

    fn krate(name: &str, version: &str, rest: &str) -> String {
        format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n{rest}")
    }

    fn list(checkout: &Checkout) -> Vec<String> {
        checkout.crates.iter()
            .map(|krate| format!("{}@{} {}", krate.name, krate.version.to_file_string(), krate.path.as_str()))
            .collect()
    }

    #[test]
    fn it_should_look_for_the_crates_where_cargo_does() {
        let checkout = read(&[
            ("Cargo.toml", &krate("root", "1.0.0", "[dependencies]\nhidden = { path = \".hidden\" }\n")),
            ("nested/deep/Cargo.toml", &krate("deep", "1.0.0", "")),
            (".hidden/Cargo.toml", &krate("hidden", "1.0.0", "")),
            (".github/Cargo.toml", &krate("github", "1.0.0", "")),
            ("target/package/Cargo.toml", &krate("built", "1.0.0", "")),
            ("nested/target/Cargo.toml", &krate("target", "1.0.0", "")),
            ("submodule/.git", ""),
            ("submodule/Cargo.toml", &krate("submodule", "1.0.0", "")),
            ("tests/invalid/Cargo.toml", "[package\n"),
        ]);

        let mut crates
            = list(&checkout);

        crates.sort();

        assert_eq!(crates, vec![
            "deep@1.0.0 nested/deep",
            "hidden@1.0.0 .hidden",
            "root@1.0.0 ",
            "target@1.0.0 nested/target",
        ]);
    }

    #[test]
    fn it_should_find_the_workspace_of_each_crate() {
        let workspace
            = |version: &str| format!("[workspace]\nexclude = [\"excluded\"]\n[workspace.package]\nversion = \"{version}\"\n");

        const INHERITED: &str
            = "version.workspace = true\n";

        let checkout = read(&[
            ("Cargo.toml", &workspace("1.0.0")),
            ("a/Cargo.toml", &format!("[package]\nname = \"a\"\n{INHERITED}")),
            ("inner/Cargo.toml", &workspace("2.0.0")),
            ("inner/b/Cargo.toml", &format!("[package]\nname = \"b\"\n{INHERITED}")),
            ("inner/c/Cargo.toml", &format!("[package]\nname = \"c\"\nworkspace = \"../..\"\n{INHERITED}")),
            ("excluded/Cargo.toml", &format!("[package]\nname = \"d\"\n{INHERITED}")),
        ]);

        let mut crates
            = list(&checkout);

        crates.sort();

        assert_eq!(crates, vec!["a@1.0.0 a", "b@2.0.0 inner/b", "c@1.0.0 inner/c"]);
        assert!(checkout.invalid_crates["d"].contains("`version`"), "{:?}", checkout.invalid_crates);
    }

    #[cfg(unix)]
    #[test]
    fn it_should_only_pack_what_is_in_the_repository() {
        let checkout = read(&[
            ("a/Cargo.toml", &krate("a", "1.0.0", "")),
            ("a/src/lib.rs", ""),
            ("a/.gitignore", ""),
            ("a/src/.git/config", ""),
            ("shared/data.txt", "shared"),
        ]);

        let root
            = checkout.folder.0.to_path_buf();

        for (target, link) in [("../shared/data.txt", "a/data.txt"), ("../shared", "a/shared"), ("..", "a/loop"), ("/etc/hostname", "a/outside"), ("nowhere", "a/broken")] {
            std::os::unix::fs::symlink(target, root.join(link)).unwrap();
        }

        let mut names = checkout.pack_crate(&checkout.crates[0]).unwrap().into_iter()
            .map(|entry| entry.name.to_file_string())
            .collect::<Vec<_>>();

        names.sort();

        assert_eq!(names, vec![".gitignore", "Cargo.toml", "data.txt", "shared/data.txt", "src/lib.rs"]);
    }

    #[rstest]
    #[case("refs/tags/v1", Some("commit"))]
    #[case("refs/tags/v2", Some("light"))]
    #[case("refs/tags/v3", None)]
    fn it_should_find_the_commit_of_the_tags(#[case] name: &str, #[case] expected: Option<&str>) {
        let references = [("refs/tags/v1", "tag"), ("refs/tags/v1^{}", "commit"), ("refs/tags/v2", "light")].into_iter()
            .map(|(name, commit)| (name.to_string(), commit.to_string()))
            .collect();

        assert_eq!(find_reference(&references, name).as_deref(), expected);
    }

    #[test]
    fn it_should_keep_a_source_on_a_single_commit() {
        let source
            = |url: &str| CargoGitSource::new(url, CargoGitRevision::DefaultBranch).unwrap();

        let sources
            = IslandGitSources::default();

        assert_eq!(sources.spell(&source("https://example.org/foo.git")), source("https://example.org/foo.git"));
        assert_eq!(sources.lock(&source("https://example.org/foo"), "a"), Some(source("https://example.org/foo.git")));
        assert_eq!(sources.lock(&source("https://example.org/foo.git"), "b"), None);
        assert_eq!(sources.lock(&source("https://example.org/bar"), "b"), Some(source("https://example.org/bar")));
    }
}
