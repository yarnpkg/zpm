use std::{cell::RefCell, future::Future, io::{self, Write}, sync::{Arc, LazyLock, Mutex as StdMutex, atomic::AtomicU32, mpsc}, thread::JoinHandle, time::{Duration, Instant, SystemTime}};

use colored::{Color, Colorize};
use dialoguer::{Confirm, Input, Password};
use itertools::Itertools;
use tokio::sync::{Mutex, RwLock, RwLockReadGuard};
use tracing::Instrument;
use zpm_config::{Configuration, LogFilter, LogLevel};
use zpm_primitives::{Descriptor, Locator};
use zpm_switch::get_bin_version;
use zpm_utils::{DataType, Path, SPINNER_FRAMES, SPINNER_FRAME_DURATION, ToHumanString, Unit};

use crate::error::Error;

const TOP_LEVEL_PREFIX: char = '·';

/// How long a silent report waits before showing that something is going
/// on; most of the work it covers is over before that.
const SILENT_PROGRESS_DELAY: Duration = Duration::from_millis(200);

pub static REPORT: LazyLock<RwLock<Option<StreamReport>>> = LazyLock::new(|| RwLock::new(None));

pub async fn set_current_report(report: StreamReport) {
    REPORT.write().await.replace(report);
}

pub async fn current_report() -> RwLockReadGuard<'static, Option<StreamReport>> {
    REPORT.read().await
}

/// Non-blocking attempt to read the active report; for sync code
/// paths already inside a Tokio context.
pub fn try_current_report() -> Option<RwLockReadGuard<'static, Option<StreamReport>>> {
    REPORT.try_read().ok()
}

/// Runs `f` against the active report if one is installed and the
/// lock is available; returns `true` when `f` ran.
pub fn if_active<F: FnOnce(&StreamReport)>(f: F) -> bool {
    let Some(guard) = try_current_report() else {
        return false;
    };

    let Some(report) = guard.as_ref() else {
        return false;
    };

    f(report);
    true
}

/// Async sibling of `if_active`: awaits the lock.
pub async fn if_active_async<F: FnOnce(&StreamReport)>(f: F) -> bool {
    let guard = current_report().await;

    let Some(report) = guard.as_ref() else {
        return false;
    };

    f(report);
    true
}

/// Emits an info banner via the active report.
pub async fn info_banner(message: impl AsRef<str>) {
    if_active_async(|r| {
        r.info(message.as_ref().to_string());
    }).await;
}

pub async fn async_section<F: Future>(name: &str, f: F) -> F::Output {
    let span
        = StreamReport::section_span(name);
    let report_span
        = span.clone();
    let section_name
        = name.to_string();

    async move {
        current_report().await.as_ref().map(|r| {
            r.push_section_with_span(section_name.clone(), report_span.clone());
        });

        let res
            = f.await;

        current_report().await.as_ref().map(|r| {
            r.pop_section();
        });

        res
    }.instrument(span).await
}

pub async fn error_handler<T, F: Future<Output = Result<(), Error>>>(f: F) -> () {
    let res = f.await;

    if let Err(e) = &res {
        current_report().await.as_ref().map(|r| {
            r.error(e.clone());
        });
    }

    ()
}

pub enum ReportContext {
    Descriptor(Descriptor),
    Locator(Locator),
}

tokio::task_local! {
    static CONTEXT: RefCell<Option<ReportContext>>;
}

pub async fn with_report<F, R>(report: StreamReport, f: F) -> R where F: Future<Output = R> {
    set_current_report(report).await;

    let res
        = CONTEXT.scope(RefCell::new(None), f).await;

    let report
        = REPORT.write().await.take()
            .expect("No report set");

    report.close();

    res
}

pub fn with_report_result<F, R>(report: StreamReport, f: F) -> impl Future<Output = Result<R, Error>> where F: Future<Output = Result<R, Error>> {
    // The futures we get here are typically whole commands; we move them to
    // the heap so that their size isn't multiplied by the layers of futures
    // wrapping them (each of which would otherwise keep its own copy inline).
    let f
        = Box::pin(f);

    with_report(report, async move {
        let res
            = f.await;

        if let Err(e) = &res {
            current_report().await.as_ref().map(|r| {
                r.error(e.clone());
            });

            return Err(Error::SilentError);
        }

        if current_report().await.as_ref().is_some_and(|r| r.has_filtered_errors()) {
            return Err(Error::SilentError);
        }

        res
    })
}

pub async fn with_context<F>(context: ReportContext, f: F) -> () where F: Future {
    CONTEXT.scope(RefCell::new(Some(context)), f).await;
}

pub async fn with_context_result<F, R>(context: ReportContext, f: F) -> Result<R, Error> where F: Future<Output = Result<R, Error>> {
    CONTEXT.scope(RefCell::new(Some(context)), async move {
        let res = f.await;

        if let Err(e) = &res {
            current_report().await.as_ref().map(|r| {
                r.error(e.clone());
            });
        }

        res
    }).await
}

#[derive(Debug, Default)]
pub struct StreamReportConfig {
    pub enable_progress_bars: bool,
    pub enable_timers: bool,
    pub include_version: bool,
    pub json: bool,
    pub log_filters: Vec<LogFilter>,
    pub silent_or_error: bool,

    /// What a `silent_or_error` report shows next to a spinner while it
    /// has nothing to print (and until it does); `None` for nothing.
    ///
    /// The report draws it itself rather than leaving it to its users:
    /// whoever writes on the terminal has to know what's on the current
    /// line, or the first error ends up printed after the spinner.
    pub silent_progress: Option<String>,
}

impl StreamReportConfig {
    pub fn from_config(config: &Configuration) -> Self {
        Self {
            enable_progress_bars: config.settings.enable_progress_bars.value,
            enable_timers: config.settings.enable_timers.value,
            include_version: false,
            json: false,
            log_filters: config.settings.log_filters.clone(),
            silent_or_error: false,
            silent_progress: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    pub fn color(&self) -> DataType {
        match self {
            Severity::Info => DataType::Info,
            Severity::Warning => DataType::Warning,
            Severity::Error => DataType::Error,
        }
    }
}

#[derive(Debug)]
pub enum PromptType {
    Confirm(String),
    Input(String),
    Password(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastMessageType {
    Prompt,
    Line,
}

#[derive(Debug, Default)]
pub struct ReportCounters {
    pub resolution_count: AtomicU32,
    pub fetch_count: AtomicU32,
    pub fetch_size: AtomicU32,
    pub filtered_warning_count: AtomicU32,
    pub filtered_error_count: AtomicU32,
}

#[derive(Debug)]
pub enum ReportMessage {
    Line(Severity, String),
    LogExtra(LogExtra),
    PushSection(String),
    PopSection,
    Prompt(PromptType),
}

#[derive(Debug)]
pub enum LogExtra {
    File(Path),
    Format {
        title: String,
        text: String,
    },
}

pub(crate) fn strip_ansi_codes(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();

            for ch in chars.by_ref() {
                if ch.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            output.push(ch);
        }
    }

    output
}

fn pattern_matches_log_entry(pattern: &zpm_utils::Glob, message: &str) -> bool {
    if pattern.is_match(message) {
        return true;
    }

    let raw = pattern.raw();

    let mut wrapped = String::with_capacity(raw.len() + 2);
    if !raw.starts_with('*') {
        wrapped.push('*');
    }
    wrapped.push_str(raw);
    if !raw.ends_with('*') {
        wrapped.push('*');
    }

    let mut remainder = message;
    let mut first_segment = true;

    for segment in wrapped.split('*').filter(|segment| !segment.is_empty()) {
        let Some(offset) = remainder.find(segment) else {
            return false;
        };

        if first_segment && !wrapped.starts_with('*') && offset != 0 {
            return false;
        }

        remainder = &remainder[offset + segment.len()..];
        first_segment = false;
    }

    wrapped.ends_with('*') || remainder.is_empty()
}

fn filter_matches_log_entry(filter: &LogFilter, message: &str) -> bool {
    if filter.text.value.as_ref().is_some_and(|text| text == message) {
        return true;
    }

    if filter.pattern.value.as_ref().is_some_and(|pattern| pattern_matches_log_entry(pattern, message)) {
        return true;
    }

    false
}

#[derive(Debug)]
struct SectionState {
    name: String,
    printed: bool,
    has_content: bool,
    start_time: Option<SystemTime>,
}

struct Reporter {
    config: StreamReportConfig,

    level: usize,
    indent: usize,
    counters: Arc<ReportCounters>,

    last_message_type: Option<LastMessageType>,
    buffered_lines: Option<Vec<String>>,
    log_extras: Vec<LogExtra>,
    sections: Vec<SectionState>,
    spinner_idx: Option<usize>,
    prompt_tx: mpsc::Sender<String>,

    started_at: Instant,
    silent_progress_delay: Duration,
    silent_progress_visible: bool,
    cursor_hidden: bool,
}

impl Reporter {
    pub fn new(config: StreamReportConfig, counters: Arc<ReportCounters>, prompt_tx: mpsc::Sender<String>) -> Self {
        let buffered_lines
            = config.silent_or_error.then_some(Vec::new());

        Self {
            config,
            level: 0,
            indent: 0,
            counters,
            last_message_type: None,
            buffered_lines,
            log_extras: Vec::new(),
            sections: Vec::new(),
            spinner_idx: None,
            prompt_tx,

            started_at: Instant::now(),
            silent_progress_delay: SILENT_PROGRESS_DELAY,
            silent_progress_visible: false,
            cursor_hidden: false,
        }
    }

    /// Writes what the given messages have to say. The line the cursor is
    /// on belongs to the spinner: it's erased before anything else gets
    /// written, then drawn again past the new output if requested.
    pub fn process<T: Write>(&mut self, writer: &mut T, messages: impl Iterator<Item = ReportMessage>, draw_spinner: bool) {
        self.clear_spinner(writer);

        for message in messages {
            self.report(writer, message);
        }

        if draw_spinner {
            self.write_spinner(writer);
        }
    }

    pub fn clear_spinner<T: Write>(&mut self, writer: &mut T) {
        if std::mem::take(&mut self.silent_progress_visible) {
            write!(writer, "\x1b[2K\r").unwrap();
        }

        if self.spinner_idx.is_some() {
            if !self.config.silent_or_error && self.config.enable_progress_bars {
                write!(writer, "\x1b[2K\r").unwrap();
            }
        }
    }

    pub fn write_spinner<T: Write>(&mut self, writer: &mut T) {
        if self.config.silent_or_error {
            self.write_silent_progress(writer);
            return;
        }

        if let Some(spinner_idx) = self.spinner_idx {
            if !self.config.silent_or_error && self.config.enable_progress_bars {
                let prefix
                    = Severity::Info.color().colorize("➤");
                let indent
                    = "  ".repeat(self.indent.saturating_sub(1));

                let chars = "◴◷◶◵".chars().collect_vec();
                write!(writer, "{} {}{} {}", prefix, indent, chars[spinner_idx], self.get_spinner_label()).unwrap();

                self.spinner_idx = Some((spinner_idx + 1) % chars.len());
            }
        }
    }

    fn write_silent_progress<T: Write>(&mut self, writer: &mut T) {
        let Some(label) = &self.config.silent_progress else {
            return;
        };

        let elapsed
            = self.started_at.elapsed();

        if elapsed < self.silent_progress_delay {
            return;
        }

        if !self.cursor_hidden {
            writer.write_all(b"\x1b[?25l").unwrap();
            self.cursor_hidden = true;
        }

        let frame_idx
            = (elapsed.as_millis() / SPINNER_FRAME_DURATION.as_millis()) as usize;

        write!(writer, "{} {}", SPINNER_FRAMES[frame_idx % SPINNER_FRAMES.len()], label).unwrap();

        self.silent_progress_visible = true;
    }

    fn get_plural_packages(count: u32) -> &'static str {
        if count == 1 {
            "package"
        } else {
            "packages"
        }
    }

    fn get_spinner_label(&self) -> String {
        let resolution_count
            = self.counters.resolution_count.load(std::sync::atomic::Ordering::Relaxed);
        let fetch_count
            = self.counters.fetch_count.load(std::sync::atomic::Ordering::Relaxed);
        let fetch_size
            = self.counters.fetch_size.load(std::sync::atomic::Ordering::Relaxed);

        let color
            = DataType::Custom(144, 144, 144);

        if resolution_count > 0 && fetch_count > 0 {
            color.colorize(&format!(
                "Resolved {} {}, fetched {} {} ({})",
                DataType::Number.colorize(&resolution_count.to_string()),
                Self::get_plural_packages(resolution_count),
                DataType::Number.colorize(&fetch_count.to_string()),
                Self::get_plural_packages(fetch_count),
                Unit::bytes(fetch_size).to_print_string(),
            ))
        } else if resolution_count > 0 {
            color.colorize(&format!(
                "Resolved {} {}",
                DataType::Number.colorize(&resolution_count.to_string()),
                Self::get_plural_packages(resolution_count),
            ))
        } else if fetch_count > 0 {
            color.colorize(&format!(
                "Fetched {} {} ({})",
                DataType::Number.colorize(&fetch_count.to_string()),
                Self::get_plural_packages(fetch_count),
                Unit::bytes(fetch_size).to_print_string(),
            ))
        } else {
            String::new()
        }
    }

    pub fn report<T: Write>(&mut self, writer: &mut T, message: ReportMessage) {
        match message {
            ReportMessage::Line(severity, message) => {
                self.on_line(writer, severity, &message);
            },

            ReportMessage::LogExtra(log_extra) => {
                self.log_extras.push(log_extra);
            },

            ReportMessage::PushSection(name) => {
                self.on_push_section(writer, &name);
            },

            ReportMessage::PopSection => {
                self.on_pop_section(writer);
            },

            ReportMessage::Prompt(prompt) => {
                self.on_prompt(writer, prompt);
            },
        }
    }

    fn on_start<T: Write>(&mut self, writer: &mut T) {
        if self.config.enable_progress_bars {
            writer.write_all(b"\x1b[?25l").unwrap();
            self.cursor_hidden = true;
        }
    }

    fn on_end<T: Write>(&mut self, writer: &mut T) {
        let log_extras = std::mem::take(&mut self.log_extras);

        for log_extra in &log_extras {
            let (title, log_content) = match log_extra {
                LogExtra::File(log_path) => {
                    (log_path.to_print_string(), log_path.fs_read_text().unwrap())
                },

                LogExtra::Format {title, text} => {
                    (title.clone(), text.clone())
                },
            };

            if self.config.json {
                self.write_line(writer, &title, Severity::Info);
                self.write_line(writer, &log_content, Severity::Info);
            } else {
                writeln!(writer, "\n{}\n", title.bold().underline()).unwrap();
                writeln!(writer, "{}", log_content).unwrap();
            }
        }

        let filtered_error_count
            = self.counters.filtered_error_count.load(std::sync::atomic::Ordering::Relaxed);
        let filtered_warning_count
            = self.counters.filtered_warning_count.load(std::sync::atomic::Ordering::Relaxed);

        if filtered_error_count > 0 {
            self.write_line_raw(writer, "Failed with errors", Severity::Error, 0, 0);
        } else if filtered_warning_count > 0 {
            self.write_line_raw(writer, "Done with warnings", Severity::Warning, 0, 0);
        }

        if self.cursor_hidden {
            writer.write_all(b"\x1b[?25h").unwrap();
            self.cursor_hidden = false;
        }
    }

    fn on_line<T: Write>(&mut self, writer: &mut T, severity: Severity, message: &str) {
        if self.config.silent_or_error {
            if severity == Severity::Error {
                self.stop_buffering(writer);
            }
        }

        self.write_line(writer, message, severity);
    }

    fn on_push_section<T: Write>(&mut self, _writer: &mut T, name: &str) {
        self.level += 1;

        self.indent += 1;

        self.spinner_idx = Some(0);

        self.sections.push(SectionState {
            name: name.to_string(),
            printed: false,
            has_content: false,
            start_time: self.config.enable_timers.then(SystemTime::now),
        });
    }

    fn format_prompt(&self, prompt: &str) -> String {
        prompt
            .split('\n')
            .enumerate()
            .map(|(idx, line)| {
                if idx == 0 {
                    format!("{} {}", "?".color(Color::TrueColor {r: 47, g: 186, b: 135}), line.bold())
                } else {
                    format!("  {}", line.bold())
                }
            })
            .join("\n")
    }

    fn on_prompt<T: Write>(&mut self, writer: &mut T, prompt: PromptType) {
        if let Some(last_message_type) = self.last_message_type {
            if last_message_type == LastMessageType::Line {
                writeln!(writer, "").unwrap();
            }
        }

        self.last_message_type = Some(LastMessageType::Prompt);

        match prompt {
            PromptType::Confirm(prompt) => {
                let label
                    = self.format_prompt(&prompt);

                let confirmed = Confirm::new()
                    .with_prompt(label)
                    .interact()
                    .unwrap();

                writeln!(writer, "").unwrap();

                self.prompt_tx.send(confirmed.to_string()).unwrap();
            },

            PromptType::Input(prompt) => {
                let label
                    = self.format_prompt(&prompt);

                let input = Input::<String>::new()
                    .with_prompt(label)
                    .interact_text()
                    .unwrap();

                writeln!(writer, "").unwrap();

                self.prompt_tx.send(input).unwrap();
            },

            PromptType::Password(prompt) => {
                let label
                    = self.format_prompt(&prompt);

                let password = Password::new()
                    .with_prompt(label)
                    .interact()
                    .unwrap();

                writeln!(writer, "").unwrap();

                self.prompt_tx.send(password).unwrap();
            },
        }
    }

    fn on_pop_section<T: Write>(&mut self, writer: &mut T) {
        if self.level == 0 {
            panic!("Cannot pop section when no sections are pushed");
        }

        self.spinner_idx = None;

        let spinner_label
            = self.get_spinner_label();

        self.counters.resolution_count.store(0, std::sync::atomic::Ordering::Relaxed);
        self.counters.fetch_count.store(0, std::sync::atomic::Ordering::Relaxed);
        self.counters.fetch_size.store(0, std::sync::atomic::Ordering::Relaxed);

        if !spinner_label.is_empty() {
            self.flush_pending_sections(writer);
            self.sections.last_mut().unwrap().has_content = true;
            self.write_line_raw(writer, &spinner_label, Severity::Info, self.level, self.indent);
        }

        self.indent -= 1;

        let section
            = self.sections.pop().unwrap();

        if section.printed || section.has_content {
            if let Some(start_time) = section.start_time && let Ok(elapsed) = start_time.elapsed() {
                self.write_line_raw(writer, &format!("└ Completed in {}", Unit::duration_ms_raw(elapsed.as_millis()).to_print_string()), Severity::Info, self.level, self.indent);
            } else {
                self.write_line_raw(writer, "└ Completed", Severity::Info, self.level, self.indent);
            }
        }

        self.level -= 1;
    }

    fn format_indent_at(level: usize, indent: usize) -> String {
        if level > 0 {
            "│ ".repeat(indent)
        } else {
            format!("{} ", TOP_LEVEL_PREFIX)
        }
    }

    fn format_prefix_at(severity: Severity, level: usize, indent: usize) -> String {
        format!("{} {}", severity.color().colorize("➤"), Self::format_indent_at(level, indent))
    }

    fn write_line<T: Write>(&mut self, writer: &mut T, line: &str, severity: Severity) {
        self.flush_pending_sections(writer);

        if let Some(section) = self.sections.last_mut() {
            section.has_content = true;
        }

        self.write_line_raw(writer, line, severity, self.level, self.indent);
    }

    fn write_line_raw<T: Write>(&mut self, writer: &mut T, line: &str, severity: Severity, level: usize, indent: usize) {
        if let Some(last_message_type) = self.last_message_type {
            if last_message_type == LastMessageType::Prompt {
                writeln!(writer, "").unwrap();
            }
        }

        self.last_message_type = Some(LastMessageType::Line);

        if self.config.json {
            let type_name = match severity {
                Severity::Info => "info",
                Severity::Warning => "warning",
                Severity::Error => "error",
            };

            let payload = serde_json::json!({
                "type": type_name,
                "name": null,
                "displayName": null,
                "indent": Self::format_indent_at(level, indent),
                "data": line,
            });

            let line = serde_json::to_string(&payload).unwrap();

            if let Some(buffered_lines) = &mut self.buffered_lines {
                buffered_lines.push(line);
            } else {
                writeln!(writer, "{}", line).unwrap();
            }

            return;
        }

        let prefix
            = Self::format_prefix_at(severity, level, indent);

        if let Some(buffered_lines) = &mut self.buffered_lines {
            buffered_lines.push(format!("{}{}", prefix, line));
        } else {
            writeln!(writer, "{}{}", prefix, line).unwrap();
        }
    }

    fn flush_pending_sections<T: Write>(&mut self, writer: &mut T) {
        let mut depth = 0;

        while depth < self.sections.len() {
            if !self.sections[depth].printed {
                let name
                    = self.sections[depth].name.clone();

                self.write_line_raw(writer, &format!("┌ {}", name), Severity::Info, depth + 1, depth);

                self.sections[depth].printed = true;
            }

            depth += 1;
        }
    }

    pub fn stop_buffering<T: Write>(&mut self, writer: &mut T) {
        self.config.silent_or_error = false;

        if let Some(buffered_lines) = self.buffered_lines.take() {
            for line in buffered_lines {
                writeln!(writer, "{}", line).unwrap();
            }
        }
    }
}

pub struct StreamReport {
    pub counters: Arc<ReportCounters>,

    log_filters: Vec<LogFilter>,
    handle: JoinHandle<()>,
    break_request_tx: mpsc::Sender<bool>,
    msg_queue_tx: mpsc::Sender<ReportMessage>,
    prompt_rx: Mutex<mpsc::Receiver<String>>,
    section_spans: StdMutex<Vec<tracing::Span>>,
}

impl StreamReport {
    pub fn new(config: StreamReportConfig) -> Self {
        let counters
            = Arc::new(ReportCounters::default());

        let (break_request_tx, break_request_rx)
            = mpsc::channel::<bool>();
        let (msg_queue_tx, msg_queue_rx)
            = mpsc::channel::<ReportMessage>();
        let (prompt_tx, prompt_rx)
            = mpsc::channel::<String>();

        let log_filters
            = config.log_filters.clone();

        let mut reporter
            = Reporter::new(config, counters.clone(), prompt_tx);

        let handle = std::thread::spawn(move || {
            if reporter.config.enable_progress_bars {
                let mut stdout = io::stdout();
                reporter.on_start(&mut stdout);
                stdout.flush().unwrap();
            }

            if reporter.config.include_version {
                let version_line = format!("Yarn {}", get_bin_version());
                let version_line = if reporter.config.json {
                    version_line
                } else {
                    version_line.bold().to_string()
                };

                reporter.write_line(&mut io::stdout(), &version_line, Severity::Info);
            }

            loop {
                let break_request
                    = break_request_rx.recv_timeout(Duration::from_millis(50));

                let is_closing
                    = break_request == Ok(true);

                let mut stdout
                    = io::stdout();

                reporter.process(&mut stdout, msg_queue_rx.try_iter(), !is_closing);

                stdout.flush().unwrap();

                if is_closing {
                    break;
                }
            }

            let mut stdout = io::stdout();
            reporter.on_end(&mut stdout);
            stdout.flush().unwrap();
        });

        Self {
            counters,
            log_filters,
            handle,
            break_request_tx,
            msg_queue_tx,
            prompt_rx: Mutex::new(prompt_rx),
            section_spans: StdMutex::new(Vec::new()),
        }
    }

    pub fn info(&self, message: String) -> bool {
        self.line(Severity::Info, message)
    }

    pub fn warn(&self, message: String) -> bool {
        self.line(Severity::Warning, message)
    }

    pub fn add_log_file(&self, log_path: Path) {
        self.report(ReportMessage::LogExtra(LogExtra::File(log_path)));
    }

    pub fn add_log_format(&self, title: String, text: String) {
        self.report(ReportMessage::LogExtra(LogExtra::Format {
            title,
            text,
        }));
    }

    pub fn error(&self, error: Error) -> bool {
        let mut emitted = false;

        if !matches!(error, Error::SilentError) {
            emitted = self.line(Severity::Error, error.to_string());
        }

        if let Error::ChildProcessFailedWithLog(_, log_path) = error {
            self.add_log_file(log_path);
        }

        emitted
    }

    pub fn push_section(&self, name: String) {
        let span
            = Self::section_span(&name);

        self.push_section_with_span(name, span);
    }

    fn section_span(name: &str) -> tracing::Span {
        tracing::info_span!(
            target: "yarn::report",
            "yarn.report.section",
            section.name = %name,
        )
    }

    fn push_section_with_span(&self, name: String, span: tracing::Span) {
        span.in_scope(|| {
            self.report(ReportMessage::PushSection(name));
        });

        self.section_spans
            .lock()
            .unwrap()
            .push(span);
    }

    pub fn pop_section(&self) {
        let span
            = self.section_spans
                .lock()
                .unwrap()
                .pop();

        if let Some(span) = span {
            span.in_scope(|| {
                self.report(ReportMessage::PopSection);
            });

            return;
        }

        self.report(ReportMessage::PopSection);
    }

    fn with_content_prefix(&self, mut message: String) -> String {
        // Reports can be emitted from tasks that don't carry a context (for
        // example the island solver, which runs on a blocking thread)
        let message_fallback
            = message.clone();

        let result = CONTEXT.try_with(move |context: &RefCell<Option<ReportContext>>| {
            let context
                = context.borrow();

            let Some(context) = context.as_ref() else {
                return message;
            };

            let prefix = match context {
                ReportContext::Descriptor(descriptor) => descriptor.to_print_string(),
                ReportContext::Locator(locator) => locator.to_print_string(),
            };

            message.reserve(prefix.len() + 2 + message.len());

            message.insert_str(0, &prefix);
            message.insert_str(prefix.len(), ": ");

            message
        });

        result.unwrap_or(message_fallback)
    }

    fn line(&self, severity: Severity, message: String) -> bool {
        let message
            = self.with_content_prefix(message);

        let Some((severity, was_filtered)) = self.apply_log_filters(severity, &message) else {
            return false;
        };

        if was_filtered {
            match severity {
                Severity::Info => {},
                Severity::Warning => {
                    self.counters.filtered_warning_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                },
                Severity::Error => {
                    self.counters.filtered_error_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                },
            }
        }

        self.report(ReportMessage::Line(severity, message));

        true
    }

    fn apply_log_filters(&self, severity: Severity, message: &str) -> Option<(Severity, bool)> {
        if self.log_filters.is_empty() {
            return Some((severity, false));
        }

        let message
            = strip_ansi_codes(message);

        for filter in &self.log_filters {
            if !filter_matches_log_entry(filter, &message) {
                continue;
            }

            return match filter.level.value {
                LogLevel::Discard => None,
                LogLevel::Info => Some((Severity::Info, true)),
                LogLevel::Warning => Some((Severity::Warning, true)),
                LogLevel::ErrorLevel => Some((Severity::Error, true)),
            };
        }

        Some((severity, false))
    }

    pub fn would_discard(&self, severity: Severity, message: &str) -> bool {
        self.apply_log_filters(severity, message).is_none()
    }

    pub fn has_filtered_errors(&self) -> bool {
        self.counters.filtered_error_count.load(std::sync::atomic::Ordering::Relaxed) > 0
    }

    fn report(&self, message: ReportMessage) {
        // TODO: This should let us send many messages but only wake up for the important ones
        let should_wake_up = true;

        self.msg_queue_tx.send(message).unwrap();

        if should_wake_up {
            self.break_request_tx.send(false).unwrap();
        }
    }

    pub async fn prompt(&self, prompt: PromptType) -> String {
        self.report(ReportMessage::Prompt(prompt));

        let prompt_rx
            = self.prompt_rx.lock().await;

        prompt_rx
            .recv()
            .unwrap()
    }

    pub fn close(self) {
        self.break_request_tx.send(true).unwrap();
        self.handle.join().unwrap();
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::{Arc, mpsc}};

    use super::*;

    fn make_reporter() -> Reporter {
        let (prompt_tx, _prompt_rx)
            = mpsc::channel();

        Reporter::new(
            StreamReportConfig::default(),
            Arc::new(ReportCounters::default()),
            prompt_tx,
        )
    }

    fn make_silent_reporter(silent_progress_delay: Duration) -> Reporter {
        let (prompt_tx, _prompt_rx)
            = mpsc::channel();

        let config = StreamReportConfig {
            silent_or_error: true,
            silent_progress: Some("Installing dependencies...".to_string()),
            ..Default::default()
        };

        let mut reporter
            = Reporter::new(config, Arc::new(ReportCounters::default()), prompt_tx);

        reporter.silent_progress_delay = silent_progress_delay;
        reporter
    }

    fn process(reporter: &mut Reporter, messages: Vec<ReportMessage>, draw_spinner: bool) -> String {
        let mut output
            = Vec::new();

        reporter.process(&mut output, messages.into_iter(), draw_spinner);

        String::from_utf8(output).unwrap()
    }

    #[test]
    fn silent_progress_waits_before_showing_up() {
        let mut reporter
            = make_silent_reporter(Duration::from_secs(3600));

        assert_eq!(process(&mut reporter, vec![ReportMessage::Line(Severity::Info, "Hello".to_string())], true), "");
        assert_eq!(process(&mut reporter, vec![], false), "");
    }

    #[test]
    fn silent_progress_is_redrawn_on_its_own_line() {
        let mut reporter
            = make_silent_reporter(Duration::ZERO);

        let first
            = process(&mut reporter, vec![ReportMessage::Line(Severity::Info, "Hello".to_string())], true);

        // Nothing but the spinner: the report is silent
        assert!(first.starts_with("\x1b[?25l"));
        assert!(first.ends_with(" Installing dependencies..."));
        assert!(!first.contains("Hello"));

        let second
            = process(&mut reporter, vec![], true);

        assert!(second.starts_with("\x1b[2K\r"));
        assert!(second.ends_with(" Installing dependencies..."));
    }

    #[test]
    fn silent_progress_is_erased_before_the_report_starts_printing() {
        let mut reporter
            = make_silent_reporter(Duration::ZERO);

        process(&mut reporter, vec![ReportMessage::Line(Severity::Info, "Hello".to_string())], true);

        let output = process(&mut reporter, vec![
            ReportMessage::Line(Severity::Error, "Something failed".to_string()),
            ReportMessage::Line(Severity::Info, "World".to_string()),
        ], true);

        // The buffered lines come out on the line the spinner was on
        let lines = strip_ansi_codes(output.strip_prefix("\x1b[2K\r").unwrap())
            .lines()
            .map(|line| line.to_string())
            .collect_vec();

        assert_eq!(lines, vec![
            "➤ · Hello",
            "➤ · Something failed",
            "➤ · World",
        ]);

        // And the report is no longer silent, so neither is there anything
        // left to erase nor a reason to come back
        assert_eq!(process(&mut reporter, vec![], true), "");
    }

    #[test]
    fn silent_progress_is_erased_when_the_report_closes() {
        let mut reporter
            = make_silent_reporter(Duration::ZERO);

        process(&mut reporter, vec![], true);

        let mut output
            = Vec::new();

        reporter.process(&mut output, std::iter::empty(), false);
        reporter.on_end(&mut output);

        assert_eq!(String::from_utf8(output).unwrap(), "\x1b[2K\r\x1b[?25h");
    }

    #[test]
    fn format_prompt_aligns_multiline_prompts() {
        let reporter
            = make_reporter();

        assert_eq!(
            strip_ansi_codes(&reporter.format_prompt("Would you like to trust this project?\nProject: /path/to/project")),
            "? Would you like to trust this project?\n  Project: /path/to/project",
        );
    }
}
