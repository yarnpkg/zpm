//! The crates of git repositories. A repository can have many, and Cargo
//! finds them by their name wherever they are in it: a dependency never says
//! which folder its crate is in, and the ones a crate has by path are on the
//! other crates of its repository.
//!
//! Every crate from a source (a repository, and a branch, tag, or revision of
//! it) is from the same commit, as `Cargo.lock` has it. It's the one that got
//! locked, or else the latest one.

use std::{collections::{BTreeMap, BTreeSet}, future::Future, sync::{Arc, Mutex}};

use tokio::sync::OnceCell;
use zpm_formats::tar_iter::{TarIterator, TarRecord};
use zpm_git::GitSource;
use zpm_primitives::{CargoGitSelector, CargoGitSource, CargoVersion, Ident, Locator};
use zpm_utils::{FromFileString, Path, ToFileString, ToHumanString};

use crate::{
    approved_sources::check_approved_git_source,
    cargo::{
        manifest::{CARGO_MANIFEST_NAME, CargoManifests, CargoMember, parse_crate_manifest},
        summary::CrateSummary,
        workspace::summarize_git_crate,
    },
    error::Error,
    fetchers,
    git,
    install::InstallContext,
};

/// Values that are only computed once, even when asked for several times at
/// once. The errors aren't kept.
#[derive(Debug)]
struct Memo<K, V> {
    cells: Mutex<BTreeMap<K, Arc<OnceCell<V>>>>,
}

impl<K, V> Default for Memo<K, V> {
    fn default() -> Self {
        Self {cells: Mutex::new(BTreeMap::new())}
    }
}

impl<K: Ord + Clone, V: Clone> Memo<K, V> {
    async fn get<F: Future<Output = Result<V, Error>>>(&self, key: &K, init: impl FnOnce() -> F) -> Result<V, Error> {
        let cell = self.cells.lock().unwrap()
            .entry(key.clone())
            .or_default()
            .clone();

        // They're nested in each other, and run from deep within the solver;
        // some versions of the compiler give up on types that deep
        Box::pin(cell.get_or_try_init(init)).await.cloned()
    }
}

/// What an install already knows of the repositories.
#[derive(Debug, Default)]
pub struct CargoRepositories {
    commits: Memo<CargoGitSource, String>,
    checkouts: Memo<(CargoGitSource, String), Arc<Checkout>>,
    crates: Memo<Locator, Arc<GitCrate>>,
}

/// A crate of a repository, as its manifest describes it.
#[derive(Clone, Debug)]
pub struct GitCrate {
    pub member: CargoMember,
    pub summary: CrateSummary,
}

/// Where the repository is, for what isn't specific to Cargo.
pub fn repository(source: &CargoGitSource) -> GitSource {
    let Ok(repository)
        = GitSource::from_file_string(source.url());

    repository
}

/// Fails unless the project approved the repository. It has to be checked
/// before anything else, whether or not the crates are already there.
pub fn check_approved(context: &InstallContext<'_>, source: &CargoGitSource) -> Result<(), Error> {
    let project = context.project
        .expect("The project is required for the crates of git repositories");

    check_approved_git_source(&repository(source), &project.config.settings.approved_sources)
}

/// The commit that the crates of a source are from.
async fn resolve_commit(context: &InstallContext<'_>, source: &CargoGitSource) -> Result<String, Error> {
    if let Some(commit) = context.ecosystems.cargo.locked_commits.get(source) {
        return Ok(commit.clone());
    }

    let repository
        = repository(source);

    context.cargo_repositories.commits
        .get(source, || git::resolve_cargo_selector(context, &repository, source.selector())).await
}

pub async fn get_checkout(context: &InstallContext<'_>, source: &CargoGitSource, commit: &str) -> Result<Arc<Checkout>, Error> {
    let key
        = (source.clone(), commit.to_string());

    context.cargo_repositories.checkouts.get(&key, || async {
        Ok(Arc::new(read_repository(context, source, commit).await?))
    }).await
}

/// The files of a commit, along with those of its submodules and of theirs,
/// as Cargo clones them all. They can be from anywhere, so the project has to
/// approve them as well.
async fn read_repository(context: &InstallContext<'_>, source: &CargoGitSource, commit: &str) -> Result<Checkout, Error> {
    let mut checkout
        = CheckoutBuilder::default();

    let mut queue
        = vec![(Path::new(), repository(source), commit.to_string())];

    while let Some((folder, repository, commit)) = queue.pop() {
        let archive = git::archive_repository(context, &repository, &commit).await
            .map_err(|err| if folder.is_empty() {err} else {in_repository(source, err)})?;

        let has_submodules;

        (checkout, has_submodules) = {
            let folder
                = folder.clone();

            tokio::task::spawn_blocking(move || {
                let has_submodules
                    = checkout.add_archive(&folder, &archive)?;

                Ok::<_, Error>((checkout, has_submodules))
            }).await??
        };

        if has_submodules {
            for submodule in git::list_submodules(context, &repository, &commit).await? {
                if let Some(folder) = resolve_inside(&folder, &submodule.path) {
                    checkout.add_submodule(folder.clone());
                    queue.push((folder, submodule.source, submodule.commit));
                }
            }
        }
    }

    Ok(tokio::task::spawn_blocking(move || checkout.build()).await?)
}

/// The commit of a source, and the versions it has of a crate (several of
/// its folders may have some), the highest first.
pub async fn candidate_versions(context: &InstallContext<'_>, source: &CargoGitSource, crate_name: &Ident) -> Result<(String, Vec<CargoVersion>), Error> {
    check_approved(context, source)?;

    let commit
        = resolve_commit(context, source).await?;
    let checkout
        = get_checkout(context, source, &commit).await?;

    let mut versions = checkout.find_crates(crate_name)
        .map_err(|err| in_repository(source, err))?
        .into_iter()
        .map(|(_, member)| member.package.version)
        .collect::<Vec<_>>();

    if versions.is_empty() {
        return Err(Error::CrateNotInRepository(crate_name.to_file_string(), source.to_print_string()));
    }

    versions.sort_by_cached_key(|version| std::cmp::Reverse(version.parse()));
    versions.dedup();

    Ok((commit, versions))
}

/// What the manifest of a crate tells. It's read from the archive in the
/// cache, for the repository to only be needed once per machine.
pub async fn describe_crate(context: &InstallContext<'_>, locator: &Locator, source: &CargoGitSource) -> Result<Arc<GitCrate>, Error> {
    context.cargo_repositories.crates.get(locator, || async {
        let text
            = fetchers::cargo_git::fetch_manifest(context, locator).await?;

        let member
            = parse_crate_manifest(&Path::new().with_join_str(CARGO_MANIFEST_NAME), &text)
                .map_err(|err| in_repository(source, err))?;

        let summary
            = summarize_git_crate(&member, source)
                .map_err(|err| in_repository(source, err))?;

        Ok(Arc::new(GitCrate {member, summary}))
    }).await
}

/// Tells which repository an error about one of its files comes from.
pub fn in_repository(source: &CargoGitSource, error: Error) -> Error {
    Error::InvalidCargoRepository(source.to_print_string(), Arc::new(error))
}

/// The commit a selector leads to given those a repository lists, if it's
/// enough to tell.
pub fn find_commit(refs: &BTreeMap<String, String>, selector: &CargoGitSelector) -> Result<Option<String>, Error> {
    let find = |names: &[String]| names.iter()
        .find_map(|name| refs.get(name).cloned());

    match selector {
        CargoGitSelector::DefaultBranch => find(&["HEAD".to_string()])
            .ok_or_else(|| Error::InvalidGitBranch("HEAD".to_string()))
            .map(Some),

        CargoGitSelector::Branch(branch) => find(&[format!("refs/heads/{branch}")])
            .ok_or_else(|| Error::InvalidGitBranch(branch.clone()))
            .map(Some),

        // The annotated tags are objects of their own, which aren't the
        // commit they're about
        CargoGitSelector::Tag(tag) => find(&[format!("refs/tags/{tag}^{{}}"), format!("refs/tags/{tag}")])
            .ok_or_else(|| Error::InvalidGitBranch(tag.clone()))
            .map(Some),

        // Anything that Git makes sense of, including `refs/pull/1/head`
        CargoGitSelector::Rev(rev) => match is_full_commit(rev) {
            true => Ok(Some(rev.to_lowercase())),
            false => Ok(find(&[rev.clone()])),
        },
    }
}

pub fn is_full_commit(rev: &str) -> bool {
    rev.len() == 40 && rev.chars().all(|c| c.is_ascii_hexdigit())
}

#[derive(Clone, Debug)]
pub struct CheckoutFile {
    pub data: Arc<Vec<u8>>,
    pub is_executable: bool,

    /// Whether it's there through a symlink to one of its parent folders.
    is_linked: bool,
}

/// The files of a commit. They're read from an archive rather than from a
/// folder, for what we make of them to be the same on every system.
#[derive(Debug, Default)]
pub struct Checkout {
    files: BTreeMap<Path, CheckoutFile>,

    /// The folders that are repositories of their own.
    submodules: Vec<Path>,
}

/// Puts a checkout together from the archives of the repository and of its
/// submodules. The symlinks are only followed once they're all there, as they
/// can lead from one to another.
#[derive(Debug, Default)]
pub struct CheckoutBuilder {
    checkout: Checkout,
    links: Vec<(Path, String)>,
}

impl CheckoutBuilder {
    /// Adds the files of an archive whose entries are all in a folder.
    /// Returns whether the repository has submodules: Git has no other reason
    /// to put an empty folder in an archive, which also tells it when the
    /// `.gitmodules` file is left out of it.
    pub fn add_archive(&mut self, folder: &Path, archive: &[u8]) -> Result<bool, Error> {
        let mut directories
            = BTreeSet::new();
        let mut parents
            = BTreeSet::new();

        let mut iterator
            = TarIterator::new(archive);

        while let Some(record) = iterator.next_record()? {
            let name = match &record {
                TarRecord::File(entry) => &entry.name,
                TarRecord::Symlink {name, ..} | TarRecord::Hardlink {name, ..} | TarRecord::Directory {name} => name,
            };

            let Some(name) = strip_first_segment(name) else {
                continue;
            };

            parents.extend(name.dirname());

            match record {
                TarRecord::File(entry) => {
                    self.checkout.files.insert(folder.with_join(&name), CheckoutFile {
                        data: Arc::new(entry.data.into_owned()),
                        is_executable: entry.mode & 0o111 != 0,
                        is_linked: false,
                    });
                },

                TarRecord::Symlink {target, ..} => {
                    self.links.push((folder.with_join(&name), target));
                },

                TarRecord::Directory {..} => {
                    directories.insert(name);
                },

                // Git doesn't have any
                TarRecord::Hardlink {..} => {},
            }
        }

        Ok(!directories.is_subset(&parents))
    }

    pub fn add_submodule(&mut self, folder: Path) {
        self.checkout.submodules.push(folder);
    }

    pub fn build(mut self) -> Checkout {
        self.checkout.follow_links(self.links);
        self.checkout
    }
}

impl Checkout {
    /// Replaces the symlinks by what they point at, as the archives of the
    /// crates published on a registry do. Those that don't lead anywhere in
    /// the repository are left out.
    fn follow_links(&mut self, mut links: Vec<(Path, String)>) {
        // They may point at each other, and the folders must have what their
        // own links lead to before they get copied. This can't be expected
        // from those that don't lead anywhere, so once nothing else is left
        // the folders are taken as they are.
        for waits_for_folders in [true, false] {
            loop {
                let link_count
                    = links.len();

                let names = links.iter()
                    .map(|(name, _)| name.clone())
                    .collect::<BTreeSet<_>>();

                links.retain(|(name, target)| {
                    let is_ready = !waits_for_folders || resolve_link(name, target)
                        .is_none_or(|target| !names.iter().any(|name| target != *name && target.contains(name)));

                    !is_ready || !self.follow_link(name, target)
                });

                if links.len() == link_count {
                    break;
                }
            }
        }
    }

    fn follow_link(&mut self, name: &Path, target: &str) -> bool {
        let Some(target) = resolve_link(name, target) else {
            return false;
        };

        if let Some(file) = self.files.get(&target).cloned() {
            self.files.insert(name.clone(), file);
            return true;
        }

        // A folder can't be part of itself
        if target.is_empty() || name.as_str().starts_with(&format!("{}/", target.as_str())) {
            return false;
        }

        let linked_files = self.files_in(&target)
            .map(|(rel_path, file)| (name.with_join(&rel_path), CheckoutFile {is_linked: true, ..file.clone()}))
            .collect::<Vec<_>>();

        let has_files
            = !linked_files.is_empty();

        self.files.extend(linked_files);

        has_files
    }

    /// The files of a folder, by their path relative to it.
    pub fn files_in<'a>(&'a self, folder: &'a Path) -> impl Iterator<Item = (Path, &'a CheckoutFile)> + 'a {
        let prefix = match folder.is_empty() {
            true => String::new(),
            false => format!("{}/", folder.as_str()),
        };

        self.files.iter().filter_map(move |(path, file)| {
            let rel_path
                = path.as_str().strip_prefix(&prefix)?;

            Some((Path::from_file_string(rel_path).ok()?, file))
        })
    }

    pub fn read_text(&self, path: &Path) -> Option<String> {
        self.files.get(path)
            .map(|file| String::from_utf8_lossy(&file.data).into_owned())
    }

    /// The folders having a manifest, amongst those Cargo looks into.
    fn manifest_folders(&self) -> BTreeSet<Path> {
        let folders = self.files.iter()
            .filter(|(path, file)| path.basename() == Some(CARGO_MANIFEST_NAME) && !file.is_linked)
            .map(|(path, _)| path.dirname().unwrap_or_default())
            .collect::<BTreeSet<_>>();

        let is_visited = |folder: &Path| {
            let mut parent
                = Path::new();

            folder.as_str().split('/').filter(|name| !name.is_empty()).all(|name| {
                let is_hidden
                    = name.starts_with('.') || (name == "target" && folders.contains(&parent));

                parent = parent.with_join_str(name);

                !is_hidden
            })
        };

        folders.iter()
            .filter(|folder| is_visited(folder))
            .cloned()
            .collect()
    }

    /// The crates of the given name, by the folder they're in. Cargo only
    /// looks into the submodules for the crates that others have by path, so
    /// theirs don't count when the repository has one of its own.
    pub fn find_crates(&self, crate_name: &Ident) -> Result<Vec<(Path, CargoMember)>, Error> {
        let (submodule_folders, own_folders): (Vec<_>, Vec<_>) = self.manifest_folders().into_iter()
            .partition(|folder| self.submodules.iter().any(|submodule| submodule.contains(folder)));

        let crates
            = self.find_crates_in(own_folders, crate_name)?;

        if !crates.is_empty() {
            return Ok(crates);
        }

        self.find_crates_in(submodule_folders, crate_name)
    }

    /// The manifests that can't be read may be there for the tests of
    /// something, so they're only reported when they're the ones we look for.
    fn find_crates_in(&self, folders: Vec<Path>, crate_name: &Ident) -> Result<Vec<(Path, CargoMember)>, Error> {
        let manifests
            = CargoManifests::from_checkout(self);

        let mut crates
            = Vec::new();

        for folder in folders {
            let Ok(Some(name)) = manifests.read_crate_name(&folder) else {
                continue;
            };

            if name == crate_name.as_str() {
                let (member, _)
                    = manifests.read_path_crate(&folder)?;

                crates.push((folder, member));
            }
        }

        Ok(crates)
    }
}

/// What a symlink points at, unless it's out of the repository.
fn resolve_link(name: &Path, target: &str) -> Option<Path> {
    resolve_inside(&name.dirname().unwrap_or_default(), &Path::from_file_string(target).ok()?)
}

/// A path relative to a folder, unless it's out of the repository.
fn resolve_inside(folder: &Path, path: &Path) -> Option<Path> {
    if path.is_absolute() {
        return None;
    }

    Some(folder.with_join(path))
        .filter(|path| path.as_str() != ".." && !path.as_str().starts_with("../"))
}

fn strip_first_segment(name: &Path) -> Option<Path> {
    let (_, name)
        = name.as_str().split_once('/')?;

    Path::from_file_string(name).ok()
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    fn path(path: &str) -> Path {
        Path::from_file_string(path).unwrap()
    }

    fn checkout(files: &[(&str, &str)], links: &[(&str, &str)]) -> Checkout {
        checkout_with_submodules(files, links, &[])
    }

    fn checkout_with_submodules(files: &[(&str, &str)], links: &[(&str, &str)], submodules: &[&str]) -> Checkout {
        let mut builder
            = CheckoutBuilder::default();

        for (name, content) in files {
            builder.checkout.files.insert(path(name), CheckoutFile {
                data: Arc::new(content.as_bytes().to_vec()),
                is_executable: false,
                is_linked: false,
            });
        }

        for submodule in submodules {
            builder.add_submodule(path(submodule));
        }

        builder.links.extend(links.iter().map(|(name, target)| (path(name), target.to_string())));
        builder.build()
    }

    fn manifest(name: &str, version: &str) -> String {
        format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n")
    }

    #[test]
    fn it_should_replace_the_symlinks_by_what_they_point_at() {
        let checkout = checkout(&[
            ("LICENSE", "MIT"),
            ("shared/a.txt", "a"),
        ], &[
            ("crate/LICENSE", "../LICENSE.link"),
            ("LICENSE.link", "LICENSE"),
            ("crate/data", "../shared"),
            ("crate/outside", "../../secret"),
            ("crate/absolute", "/etc/passwd"),
            ("crate/loop", "."),
            ("crate/missing", "nothing"),
        ]);

        assert_eq!(checkout.files_in(&path("crate")).map(|(path, _)| path.to_file_string()).collect::<Vec<_>>(), vec![
            "LICENSE",
            "data/a.txt",
        ]);
    }

    #[test]
    fn it_should_follow_the_symlinks_of_the_linked_folders() {
        let checkout = checkout(&[
            ("dir/own.txt", "own"),
            ("shared/a.txt", "a"),
        ], &[
            ("a-link", "b-link"),
            ("b-link", "dir"),
            ("dir/missing", "nothing"),
            ("dir/nested.txt", "../shared/a.txt"),
            ("dir/shared", "../shared"),
        ]);

        assert_eq!(checkout.files_in(&path("a-link")).map(|(path, _)| path.to_file_string()).collect::<Vec<_>>(), vec![
            "nested.txt",
            "own.txt",
            "shared/a.txt",
        ]);
    }

    #[test]
    fn it_should_find_the_crates_where_cargo_does() {
        let foo = manifest("foo", "1.0.0");
        let old_foo = manifest("foo", "0.9.0");

        let checkout = checkout(&[
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
            ("crates/foo/Cargo.toml", &foo),
            ("legacy/foo/Cargo.toml", &old_foo),
            ("crates/bar/Cargo.toml", &manifest("bar", "1.0.0")),
            ("crates/bar/target/foo/Cargo.toml", &foo),
            (".hidden/foo/Cargo.toml", &foo),
            ("target/foo/Cargo.toml", &foo),
            ("tests/broken/Cargo.toml", "[package\n"),
        ], &[
            ("linked", "crates"),
        ]);

        let find = |name: &str| checkout.find_crates(&Ident::new(name)).unwrap().into_iter()
            .map(|(path, member)| format!("{}@{}", path.to_file_string(), member.package.version.to_file_string()))
            .collect::<Vec<_>>();

        assert_eq!(find("foo"), vec!["crates/foo@1.0.0", "legacy/foo@0.9.0"]);
        assert_eq!(find("bar"), vec!["crates/bar@1.0.0"]);
        assert!(find("baz").is_empty());
    }

    #[test]
    fn it_should_read_what_the_crates_inherit_from_their_workspace_only() {
        let checkout = checkout(&[
            ("Cargo.toml", "[workspace.package]\nversion = \"1.2.3\"\n"),
            ("a/Cargo.toml", "[package]\nname = \"a\"\nversion.workspace = true\n"),
        ], &[]);

        assert_eq!(checkout.find_crates(&Ident::new("a")).unwrap()[0].1.package.version.to_file_string(), "1.2.3");
    }

    #[test]
    fn it_should_only_use_the_crates_of_the_submodules_when_there_are_no_others() {
        let checkout = checkout_with_submodules(&[
            ("Cargo.toml", &manifest("foo", "1.0.0")),
            ("vendor/Cargo.toml", &manifest("foo", "2.0.0")),
            ("vendor/sys/Cargo.toml", &manifest("foo-sys", "3.0.0")),
            ("vendored/Cargo.toml", &manifest("bar", "1.0.0")),
        ], &[], &["vendor"]);

        let find = |name: &str| checkout.find_crates(&Ident::new(name)).unwrap().into_iter()
            .map(|(path, _)| path.to_file_string())
            .collect::<Vec<_>>();

        assert_eq!(find("foo"), vec![""]);
        assert_eq!(find("foo-sys"), vec!["vendor/sys"]);
        assert_eq!(find("bar"), vec!["vendored"]);
    }

    #[rstest]
    #[case("crates", "sys/zstd", Some("crates/sys/zstd"))]
    #[case("", "zstd", Some("zstd"))]
    #[case("crates", "../../zstd", None)]
    #[case("crates", "/zstd", None)]
    fn it_should_stay_in_the_repository(#[case] folder: &str, #[case] rel_path: &str, #[case] expected: Option<&str>) {
        assert_eq!(resolve_inside(&path(folder), &path(rel_path)), expected.map(path));
    }

    #[rstest]
    #[case(CargoGitSelector::DefaultBranch, Some("1"))]
    #[case(CargoGitSelector::Branch("feat/a".to_string()), Some("2"))]
    #[case(CargoGitSelector::Tag("v1".to_string()), Some("4"))]
    #[case(CargoGitSelector::Tag("v2".to_string()), Some("5"))]
    #[case(CargoGitSelector::Rev("refs/pull/1/head".to_string()), Some("6"))]
    #[case(CargoGitSelector::Rev("F8D1C0F2CA0FA09E4E37267525190BB08C6FFFD2".to_string()), Some("f8d1c0f2ca0fa09e4e37267525190bb08c6fffd2"))]
    #[case(CargoGitSelector::Rev("f8d1c0f".to_string()), None)]
    fn it_should_find_the_commits(#[case] selector: CargoGitSelector, #[case] expected: Option<&str>) {
        let refs = [("HEAD", "1"), ("refs/heads/feat/a", "2"), ("refs/tags/v1", "3"), ("refs/tags/v1^{}", "4"), ("refs/tags/v2", "5"), ("refs/pull/1/head", "6")].into_iter()
            .map(|(name, commit)| (name.to_string(), commit.to_string()))
            .collect();

        assert_eq!(find_commit(&refs, &selector).unwrap().as_deref(), expected);
        assert!(find_commit(&refs, &CargoGitSelector::Branch("v1".to_string())).is_err());
    }
}
