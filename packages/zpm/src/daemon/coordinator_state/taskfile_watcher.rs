use std::collections::{BTreeMap, HashMap, HashSet};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;
use zpm_primitives::Ident;
use zpm_utils::{Path, ToFileString};

pub struct TaskfileWatcher {
    watcher: RecommendedWatcher,

    /// For each workspace, the files its tasks come from (its taskfile, the
    /// root one, the included ones), whether they currently exist or not.
    workspace_sources: BTreeMap<Ident, Vec<Path>>,

    /// Reverse index: file path -> set of workspaces that depend on it.
    file_to_workspaces: HashMap<Path, HashSet<Ident>>,

    /// The directories being watched, with the number of source files each
    /// of them holds. The watches are set on the directories rather than on
    /// the files themselves: a file can only be watched while it exists,
    /// which would leave out the taskfiles that aren't created yet, and
    /// lose track of the ones that get replaced (many editors save by
    /// renaming a new file over the previous one).
    watched_directories: HashMap<Path, usize>,

    /// When disabled (one-shot standalone daemons), sources aren't watched.
    enabled: bool,
}

impl TaskfileWatcher {
    pub fn new(event_tx: mpsc::UnboundedSender<notify::Event>) -> Self {
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res {
                let _ = event_tx.send(event);
            }
        })
        .expect("failed to create taskfile watcher");

        Self {
            watcher,
            workspace_sources: BTreeMap::new(),
            file_to_workspaces: HashMap::new(),
            watched_directories: HashMap::new(),
            enabled: true,
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Register the source files for a workspace's taskfile.
    /// Replaces any previous registration for this workspace.
    pub fn register_sources(&mut self, workspace: Ident, sources: Vec<Path>) {
        if !self.enabled {
            return;
        }

        // The new sources are added before the previous ones are released,
        // so that the directories holding both stay watched throughout
        for path in &sources {
            let is_new = !self.file_to_workspaces.contains_key(path);

            self.file_to_workspaces
                .entry(path.clone())
                .or_default()
                .insert(workspace.clone());

            if is_new {
                self.watch_directory_of(path);
            }
        }

        let old_sources
            = self.workspace_sources.insert(workspace.clone(), sources.clone())
                .unwrap_or_default();

        for path in &old_sources {
            if sources.contains(path) {
                continue;
            }

            if let Some(ws_set) = self.file_to_workspaces.get_mut(path) {
                ws_set.remove(&workspace);
                if ws_set.is_empty() {
                    self.file_to_workspaces.remove(path);
                    self.unwatch_directory_of(path);
                }
            }
        }
    }

    fn watch_directory_of(&mut self, path: &Path) {
        let Some(directory) = path.dirname() else {
            return;
        };

        let count
            = self.watched_directories.entry(directory.clone()).or_insert(0);

        *count += 1;

        // A directory that doesn't exist can't be watched; its sources are
        // only followed once their workspace gets registered again
        if *count == 1 {
            let _ = self
                .watcher
                .watch(std::path::Path::new(&directory.to_file_string()), RecursiveMode::NonRecursive);
        }
    }

    fn unwatch_directory_of(&mut self, path: &Path) {
        let Some(directory) = path.dirname() else {
            return;
        };

        let Some(count) = self.watched_directories.get_mut(&directory) else {
            return;
        };

        *count -= 1;

        if *count == 0 {
            self.watched_directories.remove(&directory);
            let _ = self.watcher.unwatch(std::path::Path::new(&directory.to_file_string()));
        }
    }

    /// Resolve a notify event into the set of workspace idents whose
    /// taskfiles may have changed. The events about the other files of the
    /// watched directories resolve to nothing.
    pub fn resolve_changed_workspaces(&self, event: &notify::Event) -> Vec<Ident> {
        let mut changed: HashSet<Ident> = HashSet::new();

        for abs_path in &event.paths {
            if let Ok(path) = Path::try_from(abs_path.as_path()) {
                if let Some(workspaces) = self.file_to_workspaces.get(&path) {
                    changed.extend(workspaces.iter().cloned());
                }
            }
        }

        changed.into_iter().collect()
    }

    /// Number of files being watched.
    pub fn watched_file_count(&self) -> usize {
        self.file_to_workspaces.len()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    struct Fixture {
        watcher: TaskfileWatcher,
        events: mpsc::UnboundedReceiver<notify::Event>,
        directory: Path,
    }

    impl Fixture {
        fn new() -> Self {
            let (event_tx, events)
                = mpsc::unbounded_channel();

            // Watchers report real paths, which the temporary folder isn't
            // always made of (it goes through a symlink on macOS)
            let directory
                = Path::temp_dir().unwrap()
                    .fs_canonicalize().unwrap();

            Self {
                watcher: TaskfileWatcher::new(event_tx),
                events,
                directory,
            }
        }

        /// Tell whether the watcher reports a change for the given workspace
        /// within the given time.
        fn is_notified_within(&mut self, workspace: &Ident, timeout: Duration) -> bool {
            let deadline
                = Instant::now() + timeout;

            loop {
                while let Ok(event) = self.events.try_recv() {
                    if self.watcher.resolve_changed_workspaces(&event).contains(workspace) {
                        return true;
                    }
                }

                if Instant::now() >= deadline {
                    return false;
                }

                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn is_notified(&mut self, workspace: &Ident) -> bool {
            self.is_notified_within(workspace, Duration::from_secs(10))
        }

        /// Wait for the events of the changes made so far, and discard them.
        fn settle(&mut self) {
            std::thread::sleep(Duration::from_millis(300));
            while self.events.try_recv().is_ok() {}
        }
    }

    #[test]
    fn notifies_when_a_source_that_did_not_exist_is_created() {
        let mut fixture
            = Fixture::new();

        let workspace
            = Ident::new("test-package");
        let taskfile
            = fixture.directory.with_join_str("taskfile");

        fixture.watcher.register_sources(workspace.clone(), vec![taskfile.clone()]);

        taskfile.fs_write_text("build:\n  echo build\n").unwrap();
        assert!(fixture.is_notified(&workspace));

        fixture.settle();

        taskfile.fs_write_text("build:\n  echo rebuilt\n").unwrap();
        assert!(fixture.is_notified(&workspace));
    }

    #[test]
    fn keeps_notifying_when_a_source_is_replaced() {
        let mut fixture
            = Fixture::new();

        let workspace
            = Ident::new("test-package");
        let taskfile
            = fixture.directory.with_join_str("taskfile");
        let temporary
            = fixture.directory.with_join_str("taskfile.tmp");

        taskfile.fs_write_text("build:\n  echo build\n").unwrap();
        fixture.watcher.register_sources(workspace.clone(), vec![taskfile.clone()]);

        for version in 0..2 {
            temporary.fs_write_text(format!("build:\n  echo {version}\n")).unwrap();
            std::fs::rename(temporary.to_path_buf(), taskfile.to_path_buf()).unwrap();

            assert!(fixture.is_notified(&workspace), "replacement #{version} went unnoticed");

            fixture.settle();
        }
    }

    #[test]
    fn follows_the_sources_that_remain_after_others_are_released() {
        let mut fixture
            = Fixture::new();

        let workspace
            = Ident::new("test-package");
        let taskfile
            = fixture.directory.with_join_str("taskfile");
        let included
            = fixture.directory.with_join_str("shared.tasks");

        fixture.watcher.register_sources(workspace.clone(), vec![taskfile.clone(), included.clone()]);
        fixture.watcher.register_sources(workspace.clone(), vec![taskfile.clone()]);

        // No longer a source, although its directory is still watched
        included.fs_write_text("lint:\n").unwrap();
        assert!(!fixture.is_notified_within(&workspace, Duration::from_millis(300)));

        taskfile.fs_write_text("build:\n").unwrap();
        assert!(fixture.is_notified(&workspace));
    }
}
