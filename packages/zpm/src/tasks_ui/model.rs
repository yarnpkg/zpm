//! State of the terminal UI, independent from cursive so that it can be
//! tested on its own: the tasks declared in the project, the runs folded from
//! the events of the daemon, the output of the tasks, and what's selected.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use zpm_utils::ToFileString;
#[cfg(test)]
use zpm_utils::FromFileString;

use crate::daemon::{
    BufferedOutputLine,
    ContextualTaskId,
    DeclaredTaskInfo,
    TaskEvent,
    TaskEventState,
    TaskfileError,
    PERSISTENT_CONTEXT_ID,
};

/// How many lines of output the UI keeps per task, the same as the daemon.
const MAX_OUTPUT_LINES: usize = 10_000;

/// How many events the UI keeps, the same as the daemon.
const MAX_EVENTS: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStatus {
    Queued,
    Running,
    WarmingUp,
    Live,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::WarmingUp | Self::Live)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::WarmingUp => "warming up",
            Self::Live => "live",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// Unique across runs, including the runs of a persistent task (whose
    /// contextual id stays the same from one run to the next).
    pub id: String,
    pub task_id: ContextualTaskId,
    /// `workspace:task`
    pub key: String,
    pub status: RunStatus,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub ended_at: Option<u64>,
}

impl Run {
    pub fn duration(&self, now: u64) -> Option<u64> {
        // Runs cancelled before they started didn't take any time
        let start = self.started_at.or_else(|| {
            (self.status.is_active() && self.status != RunStatus::Queued).then_some(self.created_at)
        })?;

        Some(self.ended_at.unwrap_or(now).saturating_sub(start))
    }
}

pub fn task_key(workspace: &str, task_name: &str) -> String {
    format!("{}:{}", workspace, task_name)
}

fn status_from_state(state: &TaskEventState, is_persistent: bool) -> RunStatus {
    match state {
        TaskEventState::Scheduled => RunStatus::Queued,
        // Live notifications don't say whether the task is persistent, so
        // the started events they're turned into are fixed up here.
        TaskEventState::Started { .. } if is_persistent => RunStatus::WarmingUp,
        TaskEventState::Started { .. } => RunStatus::Running,
        TaskEventState::WarmUp { .. } => RunStatus::WarmingUp,
        TaskEventState::Live { .. } => RunStatus::Live,
        TaskEventState::Completed => RunStatus::Succeeded,
        TaskEventState::Failed { .. } => RunStatus::Failed,
        TaskEventState::Cancelled => RunStatus::Cancelled,
    }
}

fn pid_from_state(state: &TaskEventState) -> Option<u32> {
    match state {
        TaskEventState::Started { pid } | TaskEventState::WarmUp { pid } | TaskEventState::Live { pid } if *pid > 0
            => Some(*pid),

        _
            => None,
    }
}

/// Folds the events of the daemon into runs. A new run starts whenever a
/// task gets scheduled or spawned after its previous run finished.
///
/// Returns the runs from the oldest to the most recent.
pub fn build_runs(events: &[TaskEvent], persistent_keys: &BTreeSet<String>) -> Vec<Run> {
    let mut sorted: Vec<&TaskEvent>
        = events.iter().collect();

    sorted.sort_by_key(|event| event.date);

    let mut runs: Vec<Run>
        = Vec::new();

    let mut latest_by_id: HashMap<ContextualTaskId, usize>
        = HashMap::new();
    let mut count_by_id: HashMap<ContextualTaskId, usize>
        = HashMap::new();

    for event in sorted {
        let key
            = event.contextual_task_id.task_id.to_file_string();

        let is_persistent
            = persistent_keys.contains(&key) || event.contextual_task_id.context_id == PERSISTENT_CONTEXT_ID;

        let status
            = status_from_state(&event.state, is_persistent);

        let latest
            = latest_by_id.get(&event.contextual_task_id).copied();

        let starts_run
            = matches!(event.state, TaskEventState::Scheduled | TaskEventState::Started { .. } | TaskEventState::WarmUp { .. });

        let needs_new_run = match latest {
            Some(index) => !runs[index].status.is_active() && starts_run,
            None => true,
        };

        let index = if needs_new_run {
            let count
                = count_by_id.entry(event.contextual_task_id.clone()).or_default();

            *count += 1;

            runs.push(Run {
                id: format!("{}#{}", event.contextual_task_id.to_file_string(), count),
                task_id: event.contextual_task_id.clone(),
                key,
                status,
                pid: None,
                exit_code: None,
                signal: None,
                created_at: event.date,
                started_at: None,
                ended_at: None,
            });

            latest_by_id.insert(event.contextual_task_id.clone(), runs.len() - 1);
            runs.len() - 1
        } else {
            let index
                = latest.unwrap();

            // Pushing a task that's already running (a persistent one)
            // schedules it again without restarting it; and a finished run
            // doesn't go back to running.
            if matches!(event.state, TaskEventState::Scheduled) || !runs[index].status.is_active() {
                continue;
            }

            index
        };

        let run
            = &mut runs[index];

        run.status = status;
        run.pid = pid_from_state(&event.state).or(run.pid);

        if matches!(event.state, TaskEventState::Started { .. } | TaskEventState::WarmUp { .. }) && run.started_at.is_none() {
            run.started_at = Some(event.date);
        }

        if !status.is_active() {
            run.ended_at = Some(event.date);

            match &event.state {
                TaskEventState::Failed { exit_code, signal } => {
                    run.exit_code = *exit_code;
                    run.signal = *signal;
                },

                TaskEventState::Completed => {
                    run.exit_code = Some(0);
                },

                _ => {},
            }
        }
    }

    runs
}

/// A subsequence match of `pattern` in `target`, favouring consecutive
/// characters and the starts of words. Returns its score and the positions
/// (in characters) of the matched characters.
pub fn fuzzy_match(pattern: &str, target: &str) -> Option<(i32, Vec<usize>)> {
    let pattern: Vec<char>
        = pattern.chars().flat_map(char::to_lowercase).filter(|c| !c.is_whitespace()).collect();

    if pattern.is_empty() {
        return Some((0, Vec::new()));
    }

    let target: Vec<char>
        = target.chars().collect();

    let mut positions
        = Vec::with_capacity(pattern.len());

    let mut score
        = 0;

    let mut pi
        = 0;

    for (ti, &c) in target.iter().enumerate() {
        if pi == pattern.len() {
            break;
        }

        if c.to_lowercase().eq(std::iter::once(pattern[pi])) {
            let is_boundary
                = ti == 0 || matches!(target[ti - 1], ':' | '/' | '-' | '_' | '.' | '@') || (target[ti - 1].is_lowercase() && c.is_uppercase());

            let is_consecutive
                = positions.last().is_some_and(|&last: &usize| last + 1 == ti);

            score += 1;

            if is_boundary {
                score += 6;
            }

            if is_consecutive {
                score += 8;
            }

            positions.push(ti);
            pi += 1;
        }
    }

    if pi < pattern.len() {
        return None;
    }

    // Matches near the start of the task name come first
    score -= positions[0] as i32 / 4;

    Some((score, positions))
}

/// Output of a task, indexed by the position the daemon gave to each line.
#[derive(Debug, Default)]
pub struct TaskOutput {
    pub lines: BTreeMap<u64, String>,
    /// Whether the lines the daemon buffered before the UI saw them were
    /// requested already.
    pub fetched: bool,
}

impl TaskOutput {
    fn insert(&mut self, index: u64, line: String) -> bool {
        if self.lines.contains_key(&index) {
            return false;
        }

        // Lines older than the ones already dropped aren't kept either
        if self.lines.len() >= MAX_OUTPUT_LINES && self.lines.first_key_value().is_some_and(|(&first, _)| index < first) {
            return false;
        }

        self.lines.insert(index, line);

        while self.lines.len() > MAX_OUTPUT_LINES {
            self.lines.pop_first();
        }

        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Workspace {
        name: String,
        count: usize,
        collapsed: bool,
    },
    Task {
        /// Index in `Model::tasks`
        index: usize,
        key: String,
        /// Matched positions, in characters of the task name
        highlights: Vec<usize>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Workspace(String),
    Task(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    Connected,
    Disconnected(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Success,
    Danger,
}

pub struct Model {
    pub project_name: String,
    pub version: String,
    pub connection: Connection,

    pub tasks: Vec<DeclaredTaskInfo>,
    pub taskfile_errors: Vec<TaskfileError>,

    events: Vec<TaskEvent>,
    /// Most recent first
    runs: Vec<Run>,
    runs_by_key: HashMap<String, Vec<usize>>,

    outputs: HashMap<ContextualTaskId, TaskOutput>,

    pub filter: String,
    pub editing_filter: bool,
    pub collapsed: BTreeSet<String>,
    pub selection: Option<Selection>,
    /// The run whose output is shown; the latest one of the selected task
    /// (and the next ones, as they start) when unset.
    pub pinned_run: Option<String>,

    pub message: Option<(Tone, String, u64)>,

    /// Bumped whenever what the output view shows changes in a way that
    /// requires it to be rendered from scratch.
    pub output_generation: u64,
}

impl Model {
    pub fn new(project_cwd: String, version: String) -> Self {
        let project_name
            = project_cwd
                .rsplit(['/', '\\'])
                .find(|part| !part.is_empty())
                .unwrap_or(&project_cwd)
                .to_string();

        Self {
            project_name,
            version,
            connection: Connection::Connected,
            tasks: Vec::new(),
            taskfile_errors: Vec::new(),
            events: Vec::new(),
            runs: Vec::new(),
            runs_by_key: HashMap::new(),
            outputs: HashMap::new(),
            filter: String::new(),
            editing_filter: false,
            collapsed: BTreeSet::new(),
            selection: None,
            pinned_run: None,
            message: None,
            output_generation: 0,
        }
    }

    // --- Daemon data ---

    pub fn set_tasks(&mut self, mut tasks: Vec<DeclaredTaskInfo>, errors: Vec<TaskfileError>) {
        tasks.sort_by(|a, b| a.workspace.cmp(&b.workspace).then_with(|| a.task_name.cmp(&b.task_name)));

        self.tasks = tasks;
        self.taskfile_errors = errors;
        self.rebuild_runs();

        if self.selection.is_none() {
            self.selection = self.rows().into_iter().find_map(|row| match row {
                Row::Task { key, .. } => Some(Selection::Task(key)),
                Row::Workspace { .. } => None,
            });
        }
    }

    pub fn set_events(&mut self, events: Vec<TaskEvent>) {
        self.events = events;
        self.trim_events();
        self.rebuild_runs();
    }

    pub fn push_event(&mut self, event: TaskEvent) {
        self.events.push(event);
        self.trim_events();
        self.rebuild_runs();
    }

    pub fn has_seen_context(&self, context_id: &str) -> bool {
        self.events.iter().any(|event| event.contextual_task_id.context_id == context_id)
    }

    fn trim_events(&mut self) {
        if self.events.len() > MAX_EVENTS {
            let excess = self.events.len() - MAX_EVENTS;
            self.events.drain(0..excess);
        }
    }

    fn persistent_keys(&self) -> BTreeSet<String> {
        self.tasks.iter()
            .filter(|task| task.is_persistent)
            .map(|task| task_key(&task.workspace, &task.task_name))
            .collect()
    }

    fn rebuild_runs(&mut self) {
        let previous
            = self.current_run().map(|run| run.task_id.clone());

        let mut runs
            = build_runs(&self.events, &self.persistent_keys());

        runs.reverse();

        let mut runs_by_key: HashMap<String, Vec<usize>>
            = HashMap::new();

        for (index, run) in runs.iter().enumerate() {
            runs_by_key.entry(run.key.clone()).or_default().push(index);
        }

        self.runs = runs;
        self.runs_by_key = runs_by_key;

        if self.current_run().map(|run| run.task_id.clone()) != previous {
            self.output_generation += 1;
        }
    }

    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    pub fn runs_of(&self, key: &str) -> impl Iterator<Item = &Run> {
        self.runs_by_key
            .get(key)
            .into_iter()
            .flatten()
            .map(|&index| &self.runs[index])
    }

    pub fn latest_run(&self, key: &str) -> Option<&Run> {
        self.runs_of(key).next()
    }

    pub fn active_run_count(&self) -> usize {
        self.runs.iter().filter(|run| run.status.is_active()).count()
    }

    /// Appends a line the daemon notified. Returns whether it's new.
    pub fn push_output(&mut self, task_id: &ContextualTaskId, index: u64, line: String) -> bool {
        self.outputs.entry(task_id.clone()).or_default().insert(index, line)
    }

    /// Merges the lines the daemon kept for a task. Returns whether any of
    /// them was new.
    pub fn merge_output(&mut self, task_id: &ContextualTaskId, lines: Vec<BufferedOutputLine>) -> bool {
        let output
            = self.outputs.entry(task_id.clone()).or_default();

        output.fetched = true;

        let mut changed
            = false;

        for line in lines {
            changed |= output.insert(line.index, line.line);
        }

        changed
    }

    pub fn output(&self, task_id: &ContextualTaskId) -> Option<&TaskOutput> {
        self.outputs.get(task_id)
    }

    pub fn needs_fetch(&self, task_id: &ContextualTaskId) -> bool {
        !self.outputs.get(task_id).is_some_and(|output| output.fetched)
    }

    // --- Selection ---

    pub fn selected_task(&self) -> Option<&DeclaredTaskInfo> {
        let Some(Selection::Task(key)) = &self.selection else {
            return None;
        };

        self.tasks.iter().find(|task| task_key(&task.workspace, &task.task_name) == *key)
    }

    pub fn selected_key(&self) -> Option<&str> {
        match &self.selection {
            Some(Selection::Task(key)) => Some(key),
            _ => None,
        }
    }

    /// The run whose output is shown
    pub fn current_run(&self) -> Option<&Run> {
        let key
            = self.selected_key()?;

        if let Some(pinned) = &self.pinned_run
            && let Some(run) = self.runs_of(key).find(|run| run.id == *pinned) {
            return Some(run);
        }

        self.latest_run(key)
    }

    pub fn is_following(&self) -> bool {
        self.pinned_run.is_none()
    }

    fn set_selection(&mut self, selection: Option<Selection>) {
        if self.selection != selection {
            self.selection = selection;
            self.pinned_run = None;
            self.output_generation += 1;
        }
    }

    /// The rows of the task list: the tasks matching the filter, grouped by
    /// workspace.
    pub fn rows(&self) -> Vec<Row> {
        let filtering
            = !self.filter.trim().is_empty();

        let mut matches: Vec<(i32, usize, Vec<usize>)>
            = Vec::new();

        for (index, task) in self.tasks.iter().enumerate() {
            let key
                = task_key(&task.workspace, &task.task_name);

            if !filtering {
                matches.push((0, index, Vec::new()));
                continue;
            }

            let Some((score, positions)) = fuzzy_match(&self.filter, &key) else {
                continue;
            };

            // The positions are those of the key; the list shows the name
            let offset
                = task.workspace.chars().count() + 1;

            let highlights
                = positions.into_iter().filter(|&p| p >= offset).map(|p| p - offset).collect();

            matches.push((score, index, highlights));
        }

        if filtering {
            matches.sort_by(|a, b| b.0.cmp(&a.0));
        }

        // Group by workspace, the workspaces in the order of their best match
        // Each workspace, with the index and the highlights of its tasks
        type Group = (String, Vec<(usize, Vec<usize>)>);

        let mut groups: Vec<Group>
            = Vec::new();

        for (_, index, highlights) in matches {
            let workspace
                = &self.tasks[index].workspace;

            match groups.iter_mut().find(|(name, _)| name == workspace) {
                Some((_, entries)) => entries.push((index, highlights)),
                None => groups.push((workspace.clone(), vec![(index, highlights)])),
            }
        }

        let mut rows
            = Vec::new();

        for (name, entries) in groups {
            let collapsed
                = !filtering && self.collapsed.contains(&name);

            rows.push(Row::Workspace {name, count: entries.len(), collapsed});

            if collapsed {
                continue;
            }

            for (index, highlights) in entries {
                let task
                    = &self.tasks[index];

                rows.push(Row::Task {
                    index,
                    key: task_key(&task.workspace, &task.task_name),
                    highlights,
                });
            }
        }

        rows
    }

    pub fn selected_row_index(&self, rows: &[Row]) -> Option<usize> {
        let selection
            = self.selection.as_ref()?;

        rows.iter().position(|row| match (row, selection) {
            (Row::Workspace { name, .. }, Selection::Workspace(selected)) => name == selected,
            (Row::Task { key, .. }, Selection::Task(selected)) => key == selected,
            _ => false,
        })
    }

    /// Moves the selection by `delta` rows, counting only the rows that can
    /// be selected that way: the tasks, and the workspaces that are folded
    /// (the others are in the way rather than worth stopping on).
    pub fn move_selection(&mut self, delta: isize) {
        let rows
            = self.rows();

        let stops: Vec<usize> = rows.iter()
            .enumerate()
            .filter(|(_, row)| !matches!(row, Row::Workspace { collapsed: false, .. }))
            .map(|(index, _)| index)
            .collect();

        if stops.is_empty() {
            return;
        }

        // From a row that isn't a stop (an unfolded workspace), the stops
        // after it count from it
        let current = match self.selected_row_index(&rows) {
            Some(index) => match stops.binary_search(&index) {
                Ok(position) => position as isize,
                Err(position) if delta > 0 => position as isize - 1,
                Err(position) => position as isize,
            },

            None => -1,
        };

        let next
            = (current + delta).clamp(0, stops.len() as isize - 1) as usize;

        self.select_row(&rows[stops[next]].clone());
    }

    pub fn select_first_match(&mut self) {
        let rows
            = self.rows();

        if self.selected_row_index(&rows).is_some_and(|index| matches!(rows[index], Row::Task { .. })) {
            return;
        }

        if let Some(row) = rows.iter().find(|row| matches!(row, Row::Task { .. })) {
            self.select_row(&row.clone());
        }
    }

    pub fn select_row(&mut self, row: &Row) {
        match row {
            Row::Workspace { name, .. } => self.set_selection(Some(Selection::Workspace(name.clone()))),
            Row::Task { key, .. } => self.set_selection(Some(Selection::Task(key.clone()))),
        }
    }

    pub fn toggle_workspace(&mut self, name: &str) {
        if !self.collapsed.remove(name) {
            self.collapsed.insert(name.to_string());
        }
    }

    /// Selects the previous (`delta < 0`) or next run of the selected task.
    pub fn cycle_run(&mut self, delta: isize) {
        let Some(key) = self.selected_key() else {
            return;
        };

        let runs: Vec<String>
            = self.runs_of(key).map(|run| run.id.clone()).collect();

        if runs.is_empty() {
            return;
        }

        let current
            = self.current_run().and_then(|run| runs.iter().position(|id| *id == run.id)).unwrap_or(0);

        // The runs are the most recent first: going back in time moves down
        let next
            = (current as isize - delta).clamp(0, runs.len() as isize - 1) as usize;

        self.pinned_run = (next != 0).then(|| runs[next].clone());
        self.output_generation += 1;
    }

    pub fn follow_latest(&mut self) {
        if self.pinned_run.take().is_some() {
            self.output_generation += 1;
        }
    }

    pub fn select_run(&mut self, run_id: &str) {
        let Some(run) = self.runs.iter().find(|run| run.id == run_id) else {
            return;
        };

        let key
            = run.key.clone();

        let is_latest
            = self.latest_run(&key).is_some_and(|latest| latest.id == run_id);

        self.selection = Some(Selection::Task(key));
        self.pinned_run = (!is_latest).then(|| run_id.to_string());
        self.output_generation += 1;
    }

    pub fn set_message(&mut self, tone: Tone, message: impl Into<String>, now: u64) {
        self.message = Some((tone, message.into(), now));
    }
}

#[cfg(test)]
fn parse_task_id(id: &str) -> Option<ContextualTaskId> {
    ContextualTaskId::from_file_string(id).ok()
}

/// Builds of a commit carry its full hash in their version
/// (`6.0.0-git.20261130.hash-<40 hex digits>`), which is a mouthful to
/// display; seven digits tell them apart well enough.
pub fn format_version(version: &str) -> String {
    match version.rsplit_once(".hash-") {
        Some((base, hash)) if hash.len() > 7 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) => {
            format!("{}.hash-{}", base, &hash[..7])
        },

        _ => version.to_string(),
    }
}

pub fn format_duration(ms: Option<u64>) -> String {
    let Some(ms) = ms else {
        return "—".to_string();
    };

    if ms < 1000 {
        return format!("{}ms", ms);
    }

    let seconds
        = ms as f64 / 1000.0;

    if seconds < 10.0 {
        return format!("{:.1}s", seconds);
    }

    let seconds
        = ms / 1000;

    if seconds < 60 {
        return format!("{}s", seconds);
    }

    let minutes
        = seconds / 60;

    if minutes < 60 {
        return format!("{}m {:02}s", minutes, seconds % 60);
    }

    format!("{}h {:02}m", minutes / 60, minutes % 60)
}

pub fn format_relative(ms: u64, now: u64) -> String {
    let delta
        = now.saturating_sub(ms);

    match delta {
        0..5_000 => "just now".to_string(),
        5_000..60_000 => format!("{}s ago", delta / 1000),
        60_000..3_600_000 => format!("{}m ago", delta / 60_000),
        3_600_000..86_400_000 => format!("{}h ago", delta / 3_600_000),
        _ => format!("{}d ago", delta / 86_400_000),
    }
}

pub fn format_clock(ms: u64) -> String {
    use chrono::{Local, TimeZone};

    Local.timestamp_millis_opt(ms as i64)
        .single()
        .map(|date| date.format("%H:%M:%S").to_string())
        .unwrap_or_default()
}

pub fn short_context_id(context_id: &str) -> &str {
    if context_id == PERSISTENT_CONTEXT_ID {
        return "persistent";
    }

    &context_id[..context_id.len().min(8)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> ContextualTaskId {
        parse_task_id(s).unwrap()
    }

    fn event(date: u64, task: &str, state: TaskEventState) -> TaskEvent {
        TaskEvent {date, contextual_task_id: id(task), state}
    }

    fn task(workspace: &str, name: &str, is_persistent: bool) -> DeclaredTaskInfo {
        DeclaredTaskInfo {workspace: workspace.to_string(), task_name: name.to_string(), is_persistent}
    }

    #[test]
    fn folds_events_into_runs() {
        let events = vec![
            event(1, "app:build@ctx1", TaskEventState::Scheduled),
            event(2, "app:build@ctx1", TaskEventState::Started {pid: 10}),
            event(5, "app:build@ctx1", TaskEventState::Failed {exit_code: Some(2), signal: None}),
            event(6, "app:build@ctx2", TaskEventState::Scheduled),
            event(7, "app:build@ctx2", TaskEventState::Started {pid: 11}),
        ];

        let runs
            = build_runs(&events, &BTreeSet::new());

        assert_eq!(runs.len(), 2);

        assert_eq!(runs[0].status, RunStatus::Failed);
        assert_eq!(runs[0].exit_code, Some(2));
        assert_eq!(runs[0].pid, Some(10));
        assert_eq!(runs[0].duration(100), Some(3));

        assert_eq!(runs[1].status, RunStatus::Running);
        assert_eq!(runs[1].duration(10), Some(3));
    }

    #[test]
    fn splits_the_runs_of_persistent_tasks() {
        let ctx
            = format!("app:dev@{}", PERSISTENT_CONTEXT_ID);

        let events = vec![
            event(1, &ctx, TaskEventState::Scheduled),
            event(2, &ctx, TaskEventState::WarmUp {pid: 10}),
            event(3, &ctx, TaskEventState::Live {pid: 10}),
            // Pushing it again while it runs doesn't restart it
            event(4, &ctx, TaskEventState::Scheduled),
            event(5, &ctx, TaskEventState::Failed {exit_code: None, signal: Some(15)}),
            // The notification of a start doesn't say it's persistent
            event(6, &ctx, TaskEventState::Started {pid: 0}),
        ];

        let runs
            = build_runs(&events, &BTreeSet::new());

        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].status, RunStatus::Failed);
        assert_eq!(runs[0].signal, Some(15));
        assert_eq!(runs[1].status, RunStatus::WarmingUp);
        assert_ne!(runs[0].id, runs[1].id);
    }

    #[test]
    fn ignores_duplicate_terminal_events() {
        let events = vec![
            event(1, "app:build@ctx", TaskEventState::Started {pid: 1}),
            event(2, "app:build@ctx", TaskEventState::Completed),
            event(3, "app:build@ctx", TaskEventState::Completed),
            event(3, "app:build@ctx", TaskEventState::Cancelled),
        ];

        let runs
            = build_runs(&events, &BTreeSet::new());

        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, RunStatus::Succeeded);
        assert_eq!(runs[0].ended_at, Some(2));
    }

    #[test]
    fn runs_cancelled_while_queued_have_no_duration() {
        let events = vec![
            event(1, "app:deploy@ctx", TaskEventState::Scheduled),
            event(9, "app:deploy@ctx", TaskEventState::Cancelled),
        ];

        let runs
            = build_runs(&events, &BTreeSet::new());

        assert_eq!(runs[0].status, RunStatus::Cancelled);
        assert_eq!(runs[0].duration(20), None);
    }

    #[test]
    fn matches_fuzzily() {
        assert!(fuzzy_match("bld", "app:build").is_some());
        assert!(fuzzy_match("xyz", "app:build").is_none());
        assert_eq!(fuzzy_match("", "app:build"), Some((0, vec![])));

        // Consecutive characters at the start of a word score higher
        let (exact, _) = fuzzy_match("build", "app:build").unwrap();
        let (scattered, _) = fuzzy_match("build", "b-u-i-l-d").unwrap();
        assert!(exact > scattered);

        assert_eq!(fuzzy_match("ab", "app:build").unwrap().1, vec![0, 4]);
    }

    #[test]
    fn groups_rows_by_workspace() {
        let mut model
            = Model::new("/projects/acme".to_string(), "6.0.0".to_string());

        model.set_tasks(vec![
            task("lib", "test", false),
            task("app", "dev", true),
            task("app", "build", false),
        ], vec![]);

        assert_eq!(model.project_name, "acme");

        let names: Vec<String> = model.rows().iter().map(|row| match row {
            Row::Workspace { name, .. } => format!("[{}]", name),
            Row::Task { key, .. } => key.clone(),
        }).collect();

        assert_eq!(names, vec!["[app]", "app:build", "app:dev", "[lib]", "lib:test"]);

        // The first task gets selected
        assert_eq!(model.selected_key(), Some("app:build"));

        model.toggle_workspace("app");
        assert_eq!(model.rows().len(), 3);

        // Filtering expands the collapsed workspaces
        model.filter = "tst".to_string();
        let rows = model.rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1], Row::Task {index: 2, key: "lib:test".to_string(), highlights: vec![0, 2, 3]});
    }

    #[test]
    fn moves_through_the_rows() {
        let mut model
            = Model::new("/acme".to_string(), "6.0.0".to_string());

        model.set_tasks(vec![task("app", "build", false), task("app", "dev", true)], vec![]);

        model.move_selection(1);
        assert_eq!(model.selected_key(), Some("app:dev"));

        model.move_selection(1);
        assert_eq!(model.selected_key(), Some("app:dev"));

        // The header of the workspace isn't in the way
        model.move_selection(-2);
        assert_eq!(model.selected_key(), Some("app:build"));
    }

    #[test]
    fn stops_on_folded_workspaces() {
        let mut model
            = Model::new("/acme".to_string(), "6.0.0".to_string());

        model.set_tasks(vec![task("app", "build", false), task("lib", "build", false), task("lib", "test", false)], vec![]);

        model.move_selection(1);
        assert_eq!(model.selected_key(), Some("lib:build"));

        model.toggle_workspace("lib");
        model.selection = Some(Selection::Workspace("lib".to_string()));

        model.move_selection(-1);
        assert_eq!(model.selected_key(), Some("app:build"));

        model.move_selection(1);
        assert_eq!(model.selection, Some(Selection::Workspace("lib".to_string())));

        // From an unfolded workspace, the next task is the one below it
        model.toggle_workspace("lib");
        model.move_selection(1);
        assert_eq!(model.selected_key(), Some("lib:build"));
    }

    #[test]
    fn follows_the_latest_run_unless_pinned() {
        let mut model
            = Model::new("/acme".to_string(), "6.0.0".to_string());

        model.set_tasks(vec![task("app", "build", false)], vec![]);
        model.set_events(vec![
            event(1, "app:build@ctx1", TaskEventState::Started {pid: 1}),
            event(2, "app:build@ctx1", TaskEventState::Completed),
        ]);

        assert_eq!(model.current_run().unwrap().task_id, id("app:build@ctx1"));

        model.push_event(event(3, "app:build@ctx2", TaskEventState::Started {pid: 2}));
        assert_eq!(model.current_run().unwrap().task_id, id("app:build@ctx2"));

        model.cycle_run(-1);
        assert_eq!(model.current_run().unwrap().task_id, id("app:build@ctx1"));
        assert!(!model.is_following());

        model.push_event(event(4, "app:build@ctx3", TaskEventState::Started {pid: 3}));
        assert_eq!(model.current_run().unwrap().task_id, id("app:build@ctx1"));

        model.follow_latest();
        assert_eq!(model.current_run().unwrap().task_id, id("app:build@ctx3"));
    }

    #[test]
    fn deduplicates_output_lines() {
        let mut model
            = Model::new("/acme".to_string(), "6.0.0".to_string());

        let task_id
            = id("app:build@ctx");

        assert!(model.push_output(&task_id, 2, "c".to_string()));
        assert!(model.needs_fetch(&task_id));

        let buffered = (0..3).map(|index| BufferedOutputLine {
            line: ["a", "b", "c"][index].to_string(),
            stream: "stdout".to_string(),
            index: index as u64,
        }).collect();

        assert!(model.merge_output(&task_id, buffered));
        assert!(!model.push_output(&task_id, 1, "b".to_string()));
        assert!(!model.needs_fetch(&task_id));

        let lines: Vec<&str>
            = model.output(&task_id).unwrap().lines.values().map(String::as_str).collect();

        assert_eq!(lines, vec!["a", "b", "c"]);
    }

    #[test]
    fn shortens_commit_versions() {
        assert_eq!(format_version("6.0.0-git.20261130.hash-dfbee4efe9ae2e4ce29d073b50cd9d500ef18740"), "6.0.0-git.20261130.hash-dfbee4e");
        assert_eq!(format_version("6.0.0-rc.23"), "6.0.0-rc.23");
        assert_eq!(format_version("6.0.0-rc.23.local"), "6.0.0-rc.23.local");
    }

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration(None), "—");
        assert_eq!(format_duration(Some(12)), "12ms");
        assert_eq!(format_duration(Some(2_340)), "2.3s");
        assert_eq!(format_duration(Some(42_000)), "42s");
        assert_eq!(format_duration(Some(125_000)), "2m 05s");
        assert_eq!(format_duration(Some(3_720_000)), "1h 02m");
    }
}
