//! A port of the PEG grammar used by the Yarn Berry shell
//! (`@yarnpkg/parsers/sources/grammars/shell.pegjs`). The parser is a direct
//! translation of the grammar rules into recursive descent functions with
//! backtracking, so that the accepted language and the produced AST match the
//! original one (quirks included).

use crate::ast::*;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SyntaxError {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

pub fn parse_shell(source: &str, is_glob_pattern: &dyn Fn(&str) -> bool) -> Result<ShellLine, SyntaxError> {
    let mut parser = Parser {
        input: source.chars().collect(),
        pos: 0,
        max_fail_pos: 0,
        max_fail_expected: vec![],
        silent: 0,
        is_glob_pattern,
    };

    parser.parse_start()
}

/// What the parser expected where it failed; only formatted when the parse
/// fails, since parsing goes through many failures before succeeding.
#[derive(Clone, Copy)]
enum Expected {
    Literal(&'static str),
    Description(&'static str),
}

impl Expected {
    fn describe(self) -> String {
        match self {
            Expected::Literal(text) => format!("\"{}\"", escape_literal(text)),
            Expected::Description(description) => description.to_string(),
        }
    }
}

struct Parser<'a> {
    input: Vec<char>,
    pos: usize,
    max_fail_pos: usize,
    max_fail_expected: Vec<Expected>,
    silent: usize,
    is_glob_pattern: &'a dyn Fn(&str) -> bool,
}

fn is_special_shell_char(c: char) -> bool {
    matches!(c, '(' | ')' | '}' | '<' | '>' | '$' | '|' | '&' | ';' | ' ' | '\t' | '"' | '\'')
}

fn is_glob_special_shell_char(c: char) -> bool {
    matches!(c, '<' | '>' | '&' | ';' | ' ' | '\t' | '"' | '\'')
}

fn is_env_variable_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_identifier_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '$' | '@' | '*' | '?' | '#' | '_' | '-')
}

fn is_hex_char(c: char) -> bool {
    c.is_ascii_hexdigit()
}

fn is_hex_char0(c: char) -> bool {
    matches!(c, '0'..='7')
}

fn escape_literal(text: &str) -> String {
    let mut out = String::new();

    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0' => out.push_str("\\0"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02X}", c as u32)),
            c => out.push(c),
        }
    }

    out
}

impl<'a> Parser<'a> {
    fn fail(&mut self, expected: Expected) {
        if self.silent > 0 || self.pos < self.max_fail_pos {
            return;
        }

        if self.pos > self.max_fail_pos {
            self.max_fail_pos = self.pos;
            self.max_fail_expected.clear();
        }

        self.max_fail_expected.push(expected);
    }

    fn peek(&self) -> Option<char> {
        self.input.get(self.pos).copied()
    }

    fn lit(&mut self, text: &'static str) -> bool {
        let mut len = 0;

        for c in text.chars() {
            if self.input.get(self.pos + len) != Some(&c) {
                self.fail(Expected::Literal(text));
                return false;
            }

            len += 1;
        }

        self.pos += len;
        true
    }

    fn class(&mut self, predicate: impl Fn(char) -> bool, description: &'static str) -> Option<char> {
        match self.peek() {
            Some(c) if predicate(c) => {
                self.pos += 1;
                Some(c)
            },

            _ => {
                self.fail(Expected::Description(description));
                None
            },
        }
    }

    fn any(&mut self) -> Option<char> {
        match self.peek() {
            Some(c) => {
                self.pos += 1;
                Some(c)
            },

            None => {
                self.fail(Expected::Description("any character"));
                None
            },
        }
    }

    fn text(&self, start: usize) -> String {
        self.input[start..self.pos].iter().collect()
    }

    fn build_error(&self) -> SyntaxError {
        let mut expected = self.max_fail_expected.iter()
            .map(|expected| expected.describe())
            .collect::<Vec<_>>();

        expected.sort();
        expected.dedup();

        let expected_description = match expected.len() {
            0 => String::new(),
            1 => expected[0].clone(),
            2 => format!("{} or {}", expected[0], expected[1]),
            n => format!("{}, or {}", expected[..n - 1].join(", "), expected[n - 1]),
        };

        let found = match self.input.get(self.max_fail_pos) {
            Some(c) => format!("\"{}\"", escape_literal(&c.to_string())),
            None => "end of input".to_string(),
        };

        let mut line = 1;
        let mut column = 1;

        for c in &self.input[..self.max_fail_pos.min(self.input.len())] {
            if *c == '\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }

        let message = if expected.is_empty() {
            format!("Unexpected {} (line {}, column {}).", found, line, column)
        } else {
            format!("Expected {} but {} found (line {}, column {}).", expected_description, found, line, column)
        };

        SyntaxError {message, line, column}
    }

    // Start
    //   = S* line:ShellLine? { return line ? line : [] }
    fn parse_start(&mut self) -> Result<ShellLine, SyntaxError> {
        self.parse_s_star();

        let line = self.parse_shell_line()
            .unwrap_or_default();

        if self.pos != self.input.len() {
            self.fail(Expected::Description("end of input"));
            return Err(self.build_error());
        }

        Ok(line)
    }

    // S = [ \t]+
    fn parse_s(&mut self) -> bool {
        if self.class(|c| c == ' ' || c == '\t', "[ \\t]").is_none() {
            return false;
        }

        while self.class(|c| c == ' ' || c == '\t', "[ \\t]").is_some() {}
        true
    }

    fn parse_s_star(&mut self) {
        while self.class(|c| c == ' ' || c == '\t', "[ \\t]").is_some() {}
    }

    // ShellLine
    //   = command:CommandLine S* type:ShellLineType then:ShellLineThen? { return [ { command, type } ].concat(then || []) }
    //   / command:CommandLine S* type:ShellLineType? { return [ { command, type: type || ';' } ] }
    //
    // Both alternatives share the same prefix, so we only parse it once.
    fn parse_shell_line(&mut self) -> Option<ShellLine> {
        let start = self.pos;

        let Some(command) = self.parse_command_line() else {
            self.pos = start;
            return None;
        };

        self.parse_s_star();

        let Some(kind) = self.parse_shell_line_type() else {
            return Some(vec![ShellLineEntry {command, kind: ShellLineType::Sequential}]);
        };

        let mut line = vec![ShellLineEntry {command, kind}];

        if let Some(then) = self.parse_shell_line_then() {
            line.extend(then);
        }

        Some(line)
    }

    // ShellLineThen
    //   = S* then:ShellLine S* { return then }
    fn parse_shell_line_then(&mut self) -> Option<ShellLine> {
        let start = self.pos;

        self.parse_s_star();

        let Some(line) = self.parse_shell_line() else {
            self.pos = start;
            return None;
        };

        self.parse_s_star();
        Some(line)
    }

    // ShellLineType
    //   = ';'
    //   / '&'
    fn parse_shell_line_type(&mut self) -> Option<ShellLineType> {
        if self.lit(";") {
            return Some(ShellLineType::Sequential);
        }

        if self.lit("&") {
            return Some(ShellLineType::Background);
        }

        None
    }

    // CommandLine
    //   = chain:CommandChain then:CommandLineThen? { return then ? { chain, then } : { chain } }
    fn parse_command_line(&mut self) -> Option<CommandLine> {
        let chain = self.parse_command_chain()?;
        let then = self.parse_command_line_then();

        Some(CommandLine {chain, then: then.map(Box::new)})
    }

    // CommandLineThen
    //   = S* type:CommandLineType S* then:CommandLine S* { return { type, line: then } }
    fn parse_command_line_then(&mut self) -> Option<CommandLineThen> {
        let start = self.pos;

        self.parse_s_star();

        let kind = if self.lit("&&") {
            CommandLineType::And
        } else if self.lit("||") {
            CommandLineType::Or
        } else {
            self.pos = start;
            return None;
        };

        self.parse_s_star();

        let Some(line) = self.parse_command_line() else {
            self.pos = start;
            return None;
        };

        self.parse_s_star();
        Some(CommandLineThen {kind, line})
    }

    // CommandChain
    //   = main:Command then:CommandChainThen? { return then ? { ...main, then } : main }
    fn parse_command_chain(&mut self) -> Option<CommandChain> {
        let command = self.parse_command()?;
        let then = self.parse_command_chain_then();

        Some(CommandChain {command, then: then.map(Box::new)})
    }

    // CommandChainThen
    //   = S* type:CommandChainType S* then:CommandChain S* { return { type, chain: then } }
    fn parse_command_chain_then(&mut self) -> Option<CommandChainThen> {
        let start = self.pos;

        self.parse_s_star();

        let kind = if self.lit("|&") {
            PipeType::StdoutAndStderr
        } else if self.lit("|") {
            PipeType::Stdout
        } else {
            self.pos = start;
            return None;
        };

        self.parse_s_star();

        let Some(chain) = self.parse_command_chain() else {
            self.pos = start;
            return None;
        };

        self.parse_s_star();
        Some(CommandChainThen {kind, chain})
    }

    // VariableAssignment
    //   = name:EnvVariable '=' arg:StrictValueArgument S* { return { name, args: [arg] } }
    //   / name:EnvVariable '=' S* { return { name, args: [] } }
    fn parse_variable_assignment(&mut self) -> Option<EnvSegment> {
        let start = self.pos;

        let Some(name) = self.parse_env_variable() else {
            self.pos = start;
            return None;
        };

        if !self.lit("=") {
            self.pos = start;
            return None;
        }

        if let Some(arg) = self.parse_strict_value_argument() {
            self.parse_s_star();
            return Some(EnvSegment {name, args: vec![arg]});
        }

        self.parse_s_star();
        Some(EnvSegment {name, args: vec![]})
    }

    // Command
    //   = S* "(" S* subshell:ShellLine S* ")" S* args:RedirectArgument* S* { return { type: `subshell`, subshell, args } }
    //   / S* "{" S* group:ShellLine S* "}" S* args:RedirectArgument* S* { return { type: `group`, group, args } }
    //   / S* envs:VariableAssignment* S* args:Argument+ S* { return { type: `command`, args, envs } }
    //   / S* envs:VariableAssignment+ S* { return { type: `envs`, envs } }
    fn parse_command(&mut self) -> Option<Command> {
        let start = self.pos;

        if let Some(command) = self.parse_command_block("(", ")") {
            let (subshell, args) = command;
            return Some(Command::Subshell {subshell, args});
        }

        self.pos = start;

        if let Some(command) = self.parse_command_block("{", "}") {
            let (group, args) = command;
            return Some(Command::Group {group, args});
        }

        self.pos = start;
        self.parse_s_star();

        let mut envs = vec![];
        while let Some(env) = self.parse_variable_assignment() {
            envs.push(env);
        }

        self.parse_s_star();

        let mut args = vec![];
        while let Some(arg) = self.parse_argument() {
            args.push(arg);
        }

        if !args.is_empty() {
            self.parse_s_star();
            return Some(Command::Command {args, envs});
        }

        self.pos = start;
        self.parse_s_star();

        let mut envs = vec![];
        while let Some(env) = self.parse_variable_assignment() {
            envs.push(env);
        }

        if !envs.is_empty() {
            self.parse_s_star();
            return Some(Command::Envs {envs});
        }

        self.pos = start;
        None
    }

    fn parse_command_block(&mut self, open: &'static str, close: &'static str) -> Option<(ShellLine, Vec<RedirectArgument>)> {
        self.parse_s_star();

        if !self.lit(open) {
            return None;
        }

        self.parse_s_star();

        let line = self.parse_shell_line()?;

        self.parse_s_star();

        if !self.lit(close) {
            return None;
        }

        self.parse_s_star();

        let mut args = vec![];
        while let Some(arg) = self.parse_redirect_argument() {
            args.push(arg);
        }

        self.parse_s_star();

        Some((line, args))
    }

    // CommandString
    //   = leading:S? args:ValueArgument+ trailing:S? {
    //     // Empty arguments keep the surrounding whitespace, since it acts as a word separator once expanded
    //     const separator = { type: `argument`, segments: [] };
    //     return [].concat(leading ? [separator] : [], args, trailing ? [separator] : []);
    //   }
    fn parse_command_string(&mut self) -> Option<Vec<ValueArgument>> {
        let start = self.pos;

        let leading = self.parse_s();

        let mut args = vec![];
        while let Some(arg) = self.parse_value_argument() {
            args.push(arg);
        }

        if args.is_empty() {
            self.pos = start;
            return None;
        }

        let trailing = self.parse_s();

        let mut result = vec![];

        if leading {
            result.push(ValueArgument::default());
        }

        result.extend(args);

        if trailing {
            result.push(ValueArgument::default());
        }

        Some(result)
    }

    // Argument
    //   = S* arg:RedirectArgument { return arg }
    //   / S* arg:ValueArgument { return arg }
    fn parse_argument(&mut self) -> Option<Argument> {
        let start = self.pos;

        self.parse_s_star();

        if let Some(arg) = self.parse_redirect_argument() {
            return Some(Argument::Redirection(arg));
        }

        self.pos = start;
        self.parse_s_star();

        if let Some(arg) = self.parse_value_argument() {
            return Some(Argument::Value(arg));
        }

        self.pos = start;
        None
    }

    // RedirectArgument
    //   = S* fd:[0-9]? redirect:RedirectType arg:ValueArgument { return { type: `redirection`, subtype: redirect, fd: fd !== null ? parseInt(fd) : null, args: [arg] } }
    fn parse_redirect_argument(&mut self) -> Option<RedirectArgument> {
        let start = self.pos;

        self.parse_s_star();

        let fd = self.class(|c| c.is_ascii_digit(), "[0-9]")
            .and_then(|c| c.to_digit(10));

        let Some(subtype) = self.parse_redirect_type() else {
            self.pos = start;
            return None;
        };

        let Some(arg) = self.parse_value_argument() else {
            self.pos = start;
            return None;
        };

        Some(RedirectArgument {subtype, fd, args: vec![arg]})
    }

    // RedirectType
    //   = '>>'
    //   / '>&'
    //   / '>'
    //   / '<<<'
    //   / '<&'
    //   / '<'
    fn parse_redirect_type(&mut self) -> Option<RedirectType> {
        let candidates = [
            (">>", RedirectType::Append),
            (">&", RedirectType::OutputFd),
            (">", RedirectType::Output),
            ("<<<", RedirectType::HereString),
            ("<&", RedirectType::InputFd),
            ("<", RedirectType::Input),
        ];

        for (text, kind) in candidates {
            if self.lit(text) {
                return Some(kind);
            }
        }

        None
    }

    // ValueArgument
    //   = S* arg:StrictValueArgument { return arg }
    fn parse_value_argument(&mut self) -> Option<ValueArgument> {
        let start = self.pos;

        self.parse_s_star();

        let Some(arg) = self.parse_strict_value_argument() else {
            self.pos = start;
            return None;
        };

        Some(arg)
    }

    // StrictValueArgument
    //   = segments:ArgumentSegment+ { return { type: `argument`, segments: [].concat(... segments) } }
    fn parse_strict_value_argument(&mut self) -> Option<ValueArgument> {
        let mut segments = vec![];
        let mut matched = false;

        while let Some(segment) = self.parse_argument_segment() {
            segments.extend(segment);
            matched = true;
        }

        matched.then_some(ValueArgument {segments})
    }

    // ArgumentSegment
    //   = string:CQuoteString { return string }
    //   / string:SglQuoteString { return string }
    //   / string:DblQuoteString { return string }
    //   / string:PlainString { return string }
    fn parse_argument_segment(&mut self) -> Option<Vec<ArgumentSegment>> {
        if let Some(segments) = self.parse_cquote_string() {
            return Some(segments);
        }

        if let Some(segments) = self.parse_sgl_quote_string() {
            return Some(segments);
        }

        if let Some(segments) = self.parse_dbl_quote_string() {
            return Some(segments);
        }

        self.parse_plain_string()
    }

    // CQuoteString
    //   = "$'" text:CQuoteStringText "'" { return [ { type: `text`, text } ] }
    fn parse_cquote_string(&mut self) -> Option<Vec<ArgumentSegment>> {
        let start = self.pos;

        if !self.lit("$'") {
            return None;
        }

        let text = self.parse_cquote_string_text();

        if !self.lit("'") {
            self.pos = start;
            return None;
        }

        Some(vec![ArgumentSegment::Text(text)])
    }

    // SglQuoteString
    //   = "'" text:SglQuoteStringText "'" { return [ { type: `text`, text } ] }
    //
    // SglQuoteStringText
    //   = chars:[^']* { return chars.join(``) }
    fn parse_sgl_quote_string(&mut self) -> Option<Vec<ArgumentSegment>> {
        let start = self.pos;

        if !self.lit("'") {
            return None;
        }

        let mut text = String::new();
        while let Some(c) = self.class(|c| c != '\'', "[^']") {
            text.push(c);
        }

        if !self.lit("'") {
            self.pos = start;
            return None;
        }

        Some(vec![ArgumentSegment::Text(text)])
    }

    // DblQuoteString
    //   = '""' { return { type: `text`, text: `` } }
    //   / '"' segments:DblQuoteStringSegment* '"' { return segments }
    fn parse_dbl_quote_string(&mut self) -> Option<Vec<ArgumentSegment>> {
        let start = self.pos;

        if self.lit("\"\"") {
            return Some(vec![ArgumentSegment::Text(String::new())]);
        }

        if !self.lit("\"") {
            return None;
        }

        let mut segments = vec![];
        while let Some(segment) = self.parse_dbl_quote_string_segment() {
            segments.push(segment);
        }

        if !self.lit("\"") {
            self.pos = start;
            return None;
        }

        Some(segments)
    }

    // PlainString
    //   = segments:PlainStringSegment+ { return segments }
    fn parse_plain_string(&mut self) -> Option<Vec<ArgumentSegment>> {
        let mut segments = vec![];

        while let Some(segment) = self.parse_plain_string_segment() {
            segments.push(segment);
        }

        (!segments.is_empty()).then_some(segments)
    }

    // DblQuoteStringSegment
    //   = arithmetic:Arithmetic { return { type: `arithmetic`, arithmetic, quoted: true} }
    //   / shell:Subshell { return { type: `shell`, shell, quoted: true } }
    //   / variable:Variable { return { type: `variable`, ...variable, quoted: true } }
    //   / text:DblQuoteStringText { return { type: `text`, text } }
    fn parse_dbl_quote_string_segment(&mut self) -> Option<ArgumentSegment> {
        if let Some(arithmetic) = self.parse_arithmetic() {
            return Some(ArgumentSegment::Arithmetic {arithmetic, quoted: true});
        }

        if let Some(shell) = self.parse_subshell() {
            return Some(ArgumentSegment::Shell {shell, quoted: true});
        }

        if let Some(mut variable) = self.parse_variable() {
            variable.quoted = true;
            return Some(ArgumentSegment::Variable(variable));
        }

        self.parse_dbl_quote_string_text()
            .map(ArgumentSegment::Text)
    }

    // PlainStringSegment
    //   = arithmetic:Arithmetic { return { type: `arithmetic`, arithmetic, quoted: false} }
    //   / shell:Subshell { return { type: `shell`, shell, quoted: false } }
    //   / variable:Variable { return { type: `variable`, ...variable, quoted: false } }
    //   / pattern:Glob { return { type: `glob`, pattern } }
    //   / text:PlainStringText { return { type: `text`, text } }
    fn parse_plain_string_segment(&mut self) -> Option<ArgumentSegment> {
        if let Some(arithmetic) = self.parse_arithmetic() {
            return Some(ArgumentSegment::Arithmetic {arithmetic, quoted: false});
        }

        if let Some(shell) = self.parse_subshell() {
            return Some(ArgumentSegment::Shell {shell, quoted: false});
        }

        if let Some(variable) = self.parse_variable() {
            return Some(ArgumentSegment::Variable(variable));
        }

        if let Some(pattern) = self.parse_glob() {
            return Some(ArgumentSegment::Glob(pattern));
        }

        self.parse_plain_string_text()
            .map(ArgumentSegment::Text)
    }

    // DblQuoteStringText
    //   = chars:( DblQuoteEscapedChar / [^$"])+ { return chars.join(``) }
    //
    // DblQuoteEscapedChar
    //   = '\\\n' { return `` }
    //   / '\\' c:[\\$"`] { return c }
    fn parse_dbl_quote_string_text(&mut self) -> Option<String> {
        let mut text = String::new();
        let mut matched = false;

        loop {
            if self.lit("\\\n") {
                matched = true;
                continue;
            }

            let start = self.pos;
            if self.lit("\\") {
                if let Some(c) = self.class(|c| matches!(c, '\\' | '$' | '"' | '`'), "[\\\\$\"`]") {
                    text.push(c);
                    matched = true;
                    continue;
                }

                self.pos = start;
            }

            if let Some(c) = self.class(|c| c != '$' && c != '"', "[^$\"]") {
                text.push(c);
                matched = true;
                continue;
            }

            break;
        }

        matched.then_some(text)
    }

    // CQuoteStringText
    //   = chars:(CQuoteEscapedChar / [^'])* { return chars.join(``) }
    //
    // The escapes produce UTF-16 code units, like JavaScript strings, so that
    // two `\u` escapes can form a surrogate pair (`$'\uD83D\uDE00'`).
    fn parse_cquote_string_text(&mut self) -> String {
        let mut units: Vec<u16> = vec![];

        loop {
            if let Some(code) = self.parse_cquote_escaped_char() {
                match u16::try_from(code) {
                    Ok(unit) => units.push(unit),
                    Err(_) => {
                        let c = char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER);
                        units.extend(c.encode_utf16(&mut [0; 2]).iter());
                    },
                }

                continue;
            }

            if let Some(c) = self.class(|c| c != '\'', "[^']") {
                units.extend(c.encode_utf16(&mut [0; 2]).iter());
                continue;
            }

            break;
        }

        String::from_utf16_lossy(&units)
    }

    // CQuoteEscapedChar
    //   = '\\a' { return '\a' }
    //   / '\\b' { return '\b' }
    //   / '\\' [Ee] { return '\x1b' }
    //   / '\\f' { return '\f' }
    //   / '\\n' { return '\n' }
    //   / '\\r' { return '\r' }
    //   / '\\t' { return '\t' }
    //   / '\\v' { return '\v' }
    //   / '\\' c:[\\'"?] { return c }
    //   / HexCodeString
    fn parse_cquote_escaped_char(&mut self) -> Option<u32> {
        let start = self.pos;

        for (text, c) in [("\\a", '\x07'), ("\\b", '\x08')] {
            if self.lit(text) {
                return Some(c as u32);
            }
        }

        if self.lit("\\") && self.class(|c| c == 'E' || c == 'e', "[Ee]").is_some() {
            return Some(0x1b);
        }

        self.pos = start;

        for (text, c) in [("\\f", '\x0c'), ("\\n", '\n'), ("\\r", '\r'), ("\\t", '\t'), ("\\v", '\x0b')] {
            if self.lit(text) {
                return Some(c as u32);
            }
        }

        if self.lit("\\")
            && let Some(c) = self.class(|c| matches!(c, '\\' | '\'' | '"' | '?'), "[\\\\'\"?]") {
                return Some(c as u32);
            }

        self.pos = start;

        self.parse_hex_code_string()
    }

    // HexCodeString
    //   = '\\' c:HexCodeChar0 { return String.fromCharCode(parseInt(c, 16)) }
    //   / char:('\\x' c:$(HexCodeChar0 HexCodeChar / HexCodeChar0) { return String.fromCharCode(parseInt(c, 16)) })
    //   / utf8:('\\u' c:$(HexCodeChar HexCodeChar HexCodeChar HexCodeChar) { return String.fromCharCode(parseInt(c, 16)) })
    //   / utf16:('\\U' c:$(HexCodeChar HexCodeChar HexCodeChar HexCodeChar HexCodeChar HexCodeChar HexCodeChar HexCodeChar) { return String.fromCodePoint(parseInt(c, 16)) })
    //
    // Note: the original grammar defines HexCodeChar as [0-9a-fA-f], whose
    // `A-f` range accidentally includes the G-Z and [\]^_` characters; we
    // only accept actual hexadecimal digits.
    fn parse_hex_code_string(&mut self) -> Option<u32> {
        let start = self.pos;

        if self.lit("\\")
            && let Some(c) = self.class(is_hex_char0, "[0-7]") {
                return c.to_digit(16);
            }

        self.pos = start;

        if self.lit("\\x")
            && let Some(first) = self.class(is_hex_char0, "[0-7]") {
                let mut digits = first.to_string();

                if let Some(second) = self.class(is_hex_char, "[0-9a-fA-F]") {
                    digits.push(second);
                }

                return u32::from_str_radix(&digits, 16).ok();
            }

        self.pos = start;

        // `\u` gives a UTF-16 code unit, `\U` a code point
        for (prefix, len) in [("\\u", 4), ("\\U", 8)] {
            if self.lit(prefix) {
                let mut digits = String::new();

                for _ in 0..len {
                    match self.class(is_hex_char, "[0-9a-fA-F]") {
                        Some(c) => digits.push(c),
                        None => break,
                    }
                }

                if digits.len() == len {
                    return u32::from_str_radix(&digits, 16).ok();
                }
            }

            self.pos = start;
        }

        None
    }

    // PlainStringText
    //   = chars:('\\' c:. { return c } / '{}' { return '{}' } / !SpecialShellChars c:. { return c })+ { return chars.join(``) }
    fn parse_plain_string_text(&mut self) -> Option<String> {
        let mut text = String::new();
        let mut matched = false;

        loop {
            let start = self.pos;

            if self.lit("\\") {
                if let Some(c) = self.any() {
                    text.push(c);
                    matched = true;
                    continue;
                }

                self.pos = start;
            }

            if self.lit("{}") {
                text.push_str("{}");
                matched = true;
                continue;
            }

            if self.peek().is_some_and(is_special_shell_char) {
                break;
            }

            if let Some(c) = self.any() {
                text.push(c);
                matched = true;
                continue;
            }

            break;
        }

        matched.then_some(text)
    }

    // ArithmeticPrimary
    //   = sign:('-' / '+')? left:[0-9]+ '.' right:[0-9]+ { return { type: `number`, value: (sign === '-' ? -1 : 1) * parseFloat(left.join(``) + `.` + right.join(``)) } }
    //   / sign:('-' / '+')? value:[0-9]+ { return { type: `number`, value: (sign === '-' ? -1 : 1) *  parseInt(value.join(``)) } }
    //   / variable:Variable { return { type: `variable`, ...variable } }
    //   / name:Identifier { return { type: `variable`, name } }
    //   / '(' S* value:ArithmeticExpression S* ')' { return value }
    fn parse_arithmetic_primary(&mut self) -> Option<ArithmeticExpression> {
        let start = self.pos;

        let sign = match self.lit("-") {
            true => -1.0,
            false => {
                self.lit("+");
                1.0
            },
        };

        let digits_start = self.pos;
        while self.class(|c| c.is_ascii_digit(), "[0-9]").is_some() {}

        if self.pos > digits_start {
            let integer_part = self.text(digits_start);
            let after_integer = self.pos;

            if self.lit(".") {
                let decimals_start = self.pos;
                while self.class(|c| c.is_ascii_digit(), "[0-9]").is_some() {}

                if self.pos > decimals_start {
                    let decimals = self.text(decimals_start);
                    let value: f64 = format!("{}.{}", integer_part, decimals).parse().unwrap();
                    return Some(ArithmeticExpression::Number(sign * value));
                }
            }

            self.pos = after_integer;

            let value: f64 = integer_part.parse().unwrap();
            return Some(ArithmeticExpression::Number(sign * value));
        }

        self.pos = start;

        if let Some(variable) = self.parse_variable() {
            return Some(ArithmeticExpression::Variable(variable));
        }

        if let Some(name) = self.parse_identifier() {
            return Some(ArithmeticExpression::Variable(VariableSegment::new(name)));
        }

        if self.lit("(") {
            self.parse_s_star();

            if let Some(value) = self.parse_arithmetic_expression() {
                self.parse_s_star();

                if self.lit(")") {
                    return Some(value);
                }
            }
        }

        self.pos = start;
        None
    }

    fn parse_arithmetic_binary(
        &mut self,
        operand: fn(&mut Self) -> Option<ArithmeticExpression>,
        operators: [(&'static str, ArithmeticOperator); 2],
    ) -> Option<ArithmeticExpression> {
        let mut left = operand(self)?;

        'outer: loop {
            let start = self.pos;

            self.parse_s_star();

            for (text, operator) in operators {
                if self.lit(text) {
                    self.parse_s_star();

                    if let Some(right) = operand(self) {
                        left = ArithmeticExpression::Operation {
                            operator,
                            left: Box::new(left),
                            right: Box::new(right),
                        };

                        continue 'outer;
                    }

                    break;
                }
            }

            self.pos = start;
            break;
        }

        Some(left)
    }

    // ArithmeticTimesExpression
    //   = left:ArithmeticPrimary rest:(S* op:('*' / '/') S* right:ArithmeticPrimary { return { type: op === `*` ? `multiplication` : `division`, right } })* {
    //     return rest.reduce((left, right) => ({ left, ...right }), left)
    //   }
    fn parse_arithmetic_times_expression(&mut self) -> Option<ArithmeticExpression> {
        self.parse_arithmetic_binary(Self::parse_arithmetic_primary, [
            ("*", ArithmeticOperator::Multiplication),
            ("/", ArithmeticOperator::Division),
        ])
    }

    // ArithmeticExpression
    //   = left:ArithmeticTimesExpression rest:(S* op:('+' / '-') S* right:ArithmeticTimesExpression { return { type: op === `+` ? `addition` : `subtraction`, right } })* {
    //     return rest.reduce((left, right) => ({ left, ...right }), left)
    //   }
    fn parse_arithmetic_expression(&mut self) -> Option<ArithmeticExpression> {
        self.parse_arithmetic_binary(Self::parse_arithmetic_times_expression, [
            ("+", ArithmeticOperator::Addition),
            ("-", ArithmeticOperator::Subtraction),
        ])
    }

    // Arithmetic
    //   = '$((' S* arithmetic:ArithmeticExpression S* '))' { return arithmetic }
    fn parse_arithmetic(&mut self) -> Option<ArithmeticExpression> {
        let start = self.pos;

        if !self.lit("$((") {
            return None;
        }

        self.parse_s_star();

        let Some(arithmetic) = self.parse_arithmetic_expression() else {
            self.pos = start;
            return None;
        };

        self.parse_s_star();

        if !self.lit("))") {
            self.pos = start;
            return None;
        }

        Some(arithmetic)
    }

    // Subshell
    //   = '$(' command:ShellLine ')' { return command }
    fn parse_subshell(&mut self) -> Option<ShellLine> {
        let start = self.pos;

        if !self.lit("$(") {
            return None;
        }

        let Some(line) = self.parse_shell_line() else {
            self.pos = start;
            return None;
        };

        if !self.lit(")") {
            self.pos = start;
            return None;
        }

        Some(line)
    }

    // Variable
    //   = '${' name:Identifier ':-' arg:CommandString '}' { return { name, defaultValue: arg } }
    //   / '${' name:Identifier ':-}' { return { name, defaultValue: [] } }
    //   / '${' name:Identifier ':=' arg:CommandString '}' { return { name, defaultValue: arg, assign: true } }
    //   / '${' name:Identifier ':=}' { return { name, defaultValue: [], assign: true } }
    //   / '${' name:Identifier ':+' arg:CommandString '}' { return { name, alternativeValue: arg } }
    //   / '${' name:Identifier ':+}' { return { name, alternativeValue: [] } }
    //   / '${' name:Identifier '}' { return { name } }
    //   / '$' name:Identifier { return { name } }
    fn parse_variable(&mut self) -> Option<VariableSegment> {
        let start = self.pos;

        if self.lit("${")
            && let Some(name) = self.parse_identifier() {
                let after_name = self.pos;

                for operator in [":-", ":=", ":+"] {
                    for with_value in [true, false] {
                        self.pos = after_name;

                        let value = if with_value {
                            if !self.lit(operator) {
                                continue;
                            }

                            match self.parse_command_string() {
                                Some(value) => value,
                                None => continue,
                            }
                        } else {
                            let operator_and_close = match operator {
                                ":-" => ":-}",
                                ":=" => ":=}",
                                _ => ":+}",
                            };

                            if !self.lit(operator_and_close) {
                                continue;
                            }

                            vec![]
                        };

                        if with_value && !self.lit("}") {
                            continue;
                        }

                        let mut variable = VariableSegment::new(name);

                        match operator {
                            ":-" => variable.default_value = Some(value),
                            ":=" => {variable.default_value = Some(value); variable.assign = true},
                            _ => variable.alternative_value = Some(value),
                        }

                        return Some(variable);
                    }
                }

                self.pos = after_name;

                if self.lit("}") {
                    return Some(VariableSegment::new(name));
                }
            }

        self.pos = start;

        if self.lit("$")
            && let Some(name) = self.parse_identifier() {
                return Some(VariableSegment::new(name));
            }

        self.pos = start;
        None
    }

    // Glob
    //   = pattern:GlobText & { return options.isGlobPattern(pattern) } { return pattern }
    //
    // GlobText
    //   = chars:(!GlobSpecialShellChars c:. { return c })+ { return chars.join(``) }
    fn parse_glob(&mut self) -> Option<String> {
        let start = self.pos;

        while self.peek().is_some_and(|c| !is_glob_special_shell_char(c)) {
            self.pos += 1;
        }

        if self.peek().is_none() {
            self.fail(Expected::Description("any character"));
        }

        if self.pos == start {
            return None;
        }

        let pattern = self.text(start);

        if !(self.is_glob_pattern)(&pattern) {
            self.pos = start;
            return None;
        }

        Some(pattern)
    }

    // EnvVariable
    //   = [a-zA-Z0-9_]+ { return text() }
    fn parse_env_variable(&mut self) -> Option<String> {
        let start = self.pos;

        while self.class(is_env_variable_char, "[a-zA-Z0-9_]").is_some() {}

        (self.pos > start).then(|| self.text(start))
    }

    // Identifier
    //   = [$@*?#a-zA-Z0-9_-]+ { return text() }
    fn parse_identifier(&mut self) -> Option<String> {
        let start = self.pos;

        while self.class(is_identifier_char, "[$@*?#a-zA-Z0-9_\\-]").is_some() {}

        (self.pos > start).then(|| self.text(start))
    }
}
