//! From the top to the bottom:
//!
//! - A shell line is composed of multiple command lines, first separated by
//!   `;` (or `&`) and then chained by `&&` / `||`
//! - A command line is composed of multiple commands chained by `|` / `|&`
//! - A command is composed of multiple arguments separated by spaces
//! - An argument can be a value argument (sent to the underlying program), or
//!   a redirection
//! - A value argument is a combination of argument segments

pub type ShellLine = Vec<ShellLineEntry>;

#[derive(Debug, Clone, PartialEq)]
pub struct ShellLineEntry {
    pub command: CommandLine,
    pub kind: ShellLineType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellLineType {
    /// `;` (or nothing, for the last command line)
    Sequential,
    /// `&`
    Background,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandLine {
    pub chain: CommandChain,
    pub then: Option<Box<CommandLineThen>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandLineThen {
    pub kind: CommandLineType,
    pub line: CommandLine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandLineType {
    /// `&&`
    And,
    /// `||`
    Or,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandChain {
    pub command: Command,
    pub then: Option<Box<CommandChainThen>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommandChainThen {
    pub kind: PipeType,
    pub chain: CommandChain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipeType {
    /// `|`
    Stdout,
    /// `|&`
    StdoutAndStderr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Command {
        args: Vec<Argument>,
        envs: Vec<EnvSegment>,
    },
    Subshell {
        subshell: ShellLine,
        args: Vec<RedirectArgument>,
    },
    Group {
        group: ShellLine,
        args: Vec<RedirectArgument>,
    },
    Envs {
        envs: Vec<EnvSegment>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnvSegment {
    pub name: String,
    /// Either empty (`FOO=`) or a single value (`FOO=bar`)
    pub args: Vec<ValueArgument>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Argument {
    Redirection(RedirectArgument),
    Value(ValueArgument),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RedirectType {
    /// `>`
    Output,
    /// `>>`
    Append,
    /// `>&`
    OutputFd,
    /// `<`
    Input,
    /// `<&`
    InputFd,
    /// `<<<`
    HereString,
}

impl RedirectType {
    pub fn as_str(&self) -> &'static str {
        match self {
            RedirectType::Output => ">",
            RedirectType::Append => ">>",
            RedirectType::OutputFd => ">&",
            RedirectType::Input => "<",
            RedirectType::InputFd => "<&",
            RedirectType::HereString => "<<<",
        }
    }

    pub fn is_input(&self) -> bool {
        matches!(self, RedirectType::Input | RedirectType::InputFd | RedirectType::HereString)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RedirectArgument {
    pub subtype: RedirectType,
    pub fd: Option<u32>,
    pub args: Vec<ValueArgument>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ValueArgument {
    pub segments: Vec<ArgumentSegment>,
}

impl ValueArgument {
    pub fn text(text: impl Into<String>) -> Self {
        ValueArgument {
            segments: vec![ArgumentSegment::Text(text.into())],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ArgumentSegment {
    Text(String),
    Glob(String),
    Shell {
        shell: ShellLine,
        quoted: bool,
    },
    Variable(VariableSegment),
    Arithmetic {
        arithmetic: ArithmeticExpression,
        quoted: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct VariableSegment {
    pub name: String,
    /// `${NAME:-default}` (or `${NAME:=default}` when `assign` is set)
    pub default_value: Option<Vec<ValueArgument>>,
    /// Set for `${NAME:=default}`
    pub assign: bool,
    /// `${NAME:+alternative}`
    pub alternative_value: Option<Vec<ValueArgument>>,
    pub quoted: bool,
}

impl VariableSegment {
    pub fn new(name: impl Into<String>) -> Self {
        VariableSegment {
            name: name.into(),
            default_value: None,
            assign: false,
            alternative_value: None,
            quoted: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArithmeticOperator {
    Multiplication,
    Division,
    Addition,
    Subtraction,
}

impl ArithmeticOperator {
    pub fn as_str(&self) -> &'static str {
        match self {
            ArithmeticOperator::Multiplication => "*",
            ArithmeticOperator::Division => "/",
            ArithmeticOperator::Addition => "+",
            ArithmeticOperator::Subtraction => "-",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ArithmeticExpression {
    Number(f64),
    Variable(VariableSegment),
    Operation {
        operator: ArithmeticOperator,
        left: Box<ArithmeticExpression>,
        right: Box<ArithmeticExpression>,
    },
}
