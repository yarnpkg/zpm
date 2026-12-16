//! Glob support for the shell, mimicking the behavior of the libraries used by
//! the Yarn Berry shell (micromatch to decide whether a word is a glob pattern,
//! and fast-glob to resolve it against the filesystem).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use fancy_regex::Regex;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ScanResult {
    is_glob: bool,
    is_brace: bool,
}

/// Port of `picomatch.scan` (without the `scanToEnd` option): finds out
/// whether the pattern contains any glob characters.
fn scan(input: &[char]) -> ScanResult {
    let length = input.len() as isize - 1;

    let mut result = ScanResult::default();
    let mut index: isize = -1;
    let mut start: isize = 0;
    let mut brace_escaped = false;
    let mut braces = 0;

    let at = |index: isize| -> Option<char> {
        if index < 0 {
            None
        } else {
            input.get(index as usize).copied()
        }
    };

    while index < length {
        index += 1;
        let mut code = at(index);

        if code == Some('\\') {
            index += 1;
            code = at(index);

            if code == Some('{') {
                brace_escaped = true;
            }

            continue;
        }

        if brace_escaped || code == Some('{') {
            braces += 1;

            while index < length {
                index += 1;
                code = at(index);

                if code.is_none() || code == Some('\0') {
                    break;
                }

                if code == Some('\\') {
                    index += 1;
                    continue;
                }

                if code == Some('{') {
                    braces += 1;
                    continue;
                }

                if !brace_escaped && code == Some('.') {
                    index += 1;
                    code = at(index);

                    if code == Some('.') {
                        result.is_brace = true;
                        result.is_glob = true;
                        break;
                    }
                }

                if !brace_escaped && code == Some(',') {
                    result.is_brace = true;
                    result.is_glob = true;
                    break;
                }

                if code == Some('}') {
                    braces -= 1;

                    if braces == 0 {
                        result.is_brace = true;
                        break;
                    }
                }
            }

            break;
        }

        if code == Some('/') {
            if at(index - 1) == Some('.') && index == start + 1 {
                start += 2;
            }

            continue;
        }

        let is_extglob_char = matches!(code, Some('+' | '@' | '*' | '?' | '!'));
        if is_extglob_char && at(index + 1) == Some('(') {
            result.is_glob = true;
            break;
        }

        if code == Some('*') || code == Some('?') {
            result.is_glob = true;
            break;
        }

        if code == Some('[') {
            while index < length {
                index += 1;
                let next = at(index);

                if next == Some('\\') {
                    index += 1;
                    continue;
                }

                if next == Some(']') {
                    result.is_glob = true;
                    break;
                }
            }

            break;
        }

        if code == Some('!') && index == start {
            start += 1;
            continue;
        }

        if code == Some('(') {
            result.is_glob = true;
            break;
        }
    }

    result
}

/// Simplified port of the `braces` compilation step that micromatch applies
/// before parsing a pattern: we only care about the characters that affect
/// whether the result can be parsed (brackets, parentheses, and braces).
fn braces_compile(input: &[char]) -> Vec<char> {
    if input.len() < 3 {
        return input.to_vec();
    }

    #[derive(Debug)]
    enum Node {
        Text(Vec<char>),
        Comma,
        Dots,
        Block(Block),
    }

    #[derive(Debug, Default)]
    struct Block {
        open: Option<char>,
        dollar: bool,
        closed: bool,
        commas: usize,
        dots: bool,
        nodes: Vec<Node>,
    }

    impl Block {
        fn push_text(&mut self, text: &[char]) {
            if let Some(Node::Text(prev)) = self.nodes.last_mut() {
                prev.extend_from_slice(text);
            } else {
                self.nodes.push(Node::Text(text.to_vec()));
            }
        }

        fn last_char(&self) -> Option<char> {
            match self.nodes.last() {
                Some(Node::Text(text)) => text.last().copied(),
                _ => None,
            }
        }
    }

    let mut stack = vec![Block {closed: true, ..Block::default()}];
    let mut depth = 0;
    let mut index = 0;

    while index < input.len() {
        let value = input[index];
        index += 1;

        let block_open = stack.last().unwrap().open;

        match value {
            '\u{a0}' | '\u{feff}' => {},

            '\\' => {
                let next = input.get(index).copied();
                index += 1;

                match next {
                    Some(c) => stack.last_mut().unwrap().push_text(&[c]),
                    None => stack.last_mut().unwrap().push_text(&"undefined".chars().collect::<Vec<_>>()),
                }
            },

            ']' => {
                stack.last_mut().unwrap().push_text(&['\\', ']']);
            },

            '[' => {
                let mut text = vec!['['];
                let mut brackets = 1;

                while index < input.len() {
                    let next = input[index];
                    index += 1;
                    text.push(next);

                    if next == '[' {
                        brackets += 1;
                        continue;
                    }

                    if next == '\\' {
                        if let Some(c) = input.get(index) {
                            text.push(*c);
                        }

                        index += 1;
                        continue;
                    }

                    if next == ']' {
                        brackets -= 1;

                        if brackets == 0 {
                            break;
                        }
                    }
                }

                stack.last_mut().unwrap().push_text(&text);
            },

            '(' => {
                stack.push(Block {open: Some('('), ..Block::default()});
            },

            ')' if block_open == Some('(') => {
                let mut block = stack.pop().unwrap();
                block.closed = true;
                stack.last_mut().unwrap().nodes.push(Node::Block(block));
            },

            '{' => {
                depth += 1;

                let dollar = stack.last().unwrap().last_char() == Some('$');
                stack.push(Block {open: Some('{'), dollar, ..Block::default()});
            },

            '}' if block_open == Some('{') => {
                depth -= 1;

                let mut block = stack.pop().unwrap();
                block.closed = true;
                stack.last_mut().unwrap().nodes.push(Node::Block(block));
            },

            ',' if depth > 0 => {
                let block = stack.last_mut().unwrap();
                block.commas += 1;
                block.nodes.push(Node::Comma);
            },

            '.' if depth > 0 && stack.last().unwrap().commas == 0 && input.get(index) == Some(&'.') => {
                index += 1;

                let block = stack.last_mut().unwrap();
                block.dots = true;
                block.nodes.push(Node::Dots);
            },

            c => {
                stack.last_mut().unwrap().push_text(&[c]);
            },
        }
    }

    // Unclosed blocks get attached to their parents as-is
    while stack.len() > 1 {
        let block = stack.pop().unwrap();
        stack.last_mut().unwrap().nodes.push(Node::Block(block));
    }

    fn compile(node: &Node, parent_is_valid_brace: bool, out: &mut Vec<char>) {
        match node {
            Node::Text(text) => out.extend_from_slice(text),
            Node::Comma => out.push(if parent_is_valid_brace {'|'} else {','}),
            Node::Dots => out.extend_from_slice(&['.', '.']),
            Node::Block(block) => compile_block(block, out),
        }
    }

    fn compile_block(block: &Block, out: &mut Vec<char>) {
        match block.open {
            None => {
                for child in &block.nodes {
                    compile(child, false, out);
                }
            },

            Some('(') => {
                out.push('(');

                for child in &block.nodes {
                    compile(child, true, out);
                }

                if block.closed {
                    out.push(')');
                }
            },

            Some(_) => {
                let is_valid = block.closed && !block.dollar && (block.commas > 0 || block.dots);

                if is_valid && block.dots && block.commas == 0 {
                    out.extend_from_slice(&['(', 'R', ')']);
                    return;
                }

                out.push(if is_valid {'('} else {'{'});

                for child in &block.nodes {
                    compile(child, is_valid, out);
                }

                if block.closed {
                    out.push(if is_valid {')'} else {'}'});
                }
            },
        }
    }

    let mut out = vec![];
    compile_block(&stack[0], &mut out);
    out
}

const POSIX_CLASSES: &[&str] = &[
    "alnum", "alpha", "ascii", "blank", "cntrl", "digit", "graph", "lower", "print", "punct", "space", "upper", "word", "xdigit",
];

/// Simplified port of `picomatch.parse` with the `strictBrackets` option: we
/// only check whether parsing would throw.
fn picomatch_strict_check(input: &[char]) -> bool {
    let fast_path = !input.iter().any(|c| matches!(c, '/' | '(' | ')' | '[' | ']' | '{' | '}' | '"'))
        && !matches!(input.first(), Some('*' | '!'));

    if fast_path {
        return true;
    }

    let mut brackets = 0;
    let mut parens = 0;
    let mut braces = 0;
    let mut quotes = false;

    // The content of the current bracket expression, starting with "["
    let mut bracket: Vec<char> = vec![];

    let mut index = 0;

    while index < input.len() {
        let mut value = vec![input[index]];
        index += 1;

        if value[0] == '\0' {
            continue;
        }

        if value[0] == '\\' {
            let next = input.get(index).copied();

            if next == Some('/') || next == Some('.') || next == Some(';') {
                continue;
            }

            if next.is_none() {
                continue;
            }

            let slashes = input[index..].iter().take_while(|c| **c == '\\').count();
            if slashes > 2 {
                index += slashes;
            }

            if let Some(c) = input.get(index) {
                value.push(*c);
            }

            index += 1;

            if brackets == 0 {
                continue;
            }
        }

        let is_bracket_start = bracket == ['['] || bracket == ['[', '^'];

        if brackets > 0 && (value != [']'] || is_bracket_start) {
            if value == [':'] {
                let inner = &bracket[1..];

                if inner.contains(&'[') && inner.contains(&':') {
                    let idx = bracket.iter().rposition(|c| *c == '[').unwrap();
                    let rest: String = bracket[idx + 2..].iter().collect();

                    if POSIX_CLASSES.contains(&rest.as_str()) {
                        bracket.truncate(idx);
                        bracket.extend("a-z".chars());
                        index += 1;
                        continue;
                    }
                }
            }

            bracket.extend(value);
            continue;
        }

        if quotes && value != ['"'] {
            continue;
        }

        match value[0] {
            '"' => {
                quotes = !quotes;
            },

            '(' => {
                parens += 1;
            },

            ')' => {
                if parens == 0 {
                    return false;
                }

                parens -= 1;
            },

            '[' => {
                if !input[index..].contains(&']') {
                    return false;
                }

                brackets += 1;
                bracket = vec!['['];
            },

            ']' => {
                if brackets == 0 {
                    return false;
                }

                brackets -= 1;
                bracket.clear();
            },

            '{' => {
                braces += 1;
            },

            '}' => {
                if braces > 0 {
                    braces -= 1;
                }
            },

            _ => {},
        }
    }

    brackets == 0 && parens == 0 && braces == 0
}

/// Decides whether a string is a glob pattern, using the same logic as
/// micromatch (`scan(pattern).isGlob`, then `parse(pattern)` not throwing when
/// the `strictBrackets` option is set).
pub fn is_glob_pattern(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();

    if !scan(&chars).is_glob {
        return false;
    }

    picomatch_strict_check(&braces_compile(&chars))
}

/// Whether the pattern contains a brace expansion (`{a,b}`, `{1..3}`).
pub fn is_brace_expansion(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    scan(&chars).is_brace
}

/// Expands the braces of a pattern, the same way bash would (`a{b,c}` gives
/// `ab` and `ac`, `{1..3}` gives `1`, `2`, and `3`). Escaped characters are
/// kept escaped, and invalid braces are kept as-is.
pub fn expand_braces(pattern: &str) -> Vec<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut results = vec![];

    for expansion in expand_sequence(&chars) {
        let expansion: String = expansion.into_iter().collect();

        if !results.contains(&expansion) {
            results.push(expansion);
        }
    }

    results
}

/// Finds the index of the brace closing the one opened at `start`, and the
/// positions of the top-level commas within it.
fn find_brace_group(chars: &[char], start: usize) -> Option<(usize, Vec<usize>)> {
    let mut depth = 0;
    let mut commas = vec![];
    let mut index = start;

    while index < chars.len() {
        match chars[index] {
            '\\' => {
                index += 1;
            },

            '[' => {
                // Brackets are opaque
                if let Some(end) = chars[index + 1..].iter().position(|c| *c == ']') {
                    index += end + 1;
                }
            },

            '(' => {
                let mut paren_depth = 0;

                while index < chars.len() {
                    match chars[index] {
                        '\\' => index += 1,
                        '(' => paren_depth += 1,
                        ')' => {
                            paren_depth -= 1;
                            if paren_depth == 0 {
                                break;
                            }
                        },
                        _ => {},
                    }

                    index += 1;
                }
            },

            '{' => {
                depth += 1;
            },

            '}' => {
                depth -= 1;

                if depth == 0 {
                    return Some((index, commas));
                }
            },

            ',' if depth == 1 => {
                commas.push(index);
            },

            _ => {},
        }

        index += 1;
    }

    None
}

fn expand_range(body: &[char]) -> Option<Vec<Vec<char>>> {
    let body: String = body.iter().collect();
    let parts: Vec<&str> = body.split("..").collect();

    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }

    let step = match parts.get(2) {
        Some(step) => step.parse::<i64>().ok()?.unsigned_abs().max(1),
        None => 1,
    };

    let parse_int = |text: &str| -> Option<i64> {
        if text.is_empty() || !text.trim_start_matches(['-', '+']).chars().all(|c| c.is_ascii_digit()) {
            None
        } else {
            text.parse().ok()
        }
    };

    if let (Some(from), Some(to)) = (parse_int(parts[0]), parse_int(parts[1])) {
        let is_padded = |text: &str| {
            let digits = text.trim_start_matches('-');
            digits.len() > 1 && digits.starts_with('0')
        };

        let width = if is_padded(parts[0]) || is_padded(parts[1]) {
            parts[0].len().max(parts[1].len())
        } else {
            0
        };

        if (to - from).unsigned_abs() / step >= 1000 {
            return None;
        }

        let mut values = vec![];
        let mut current = from;

        loop {
            let formatted = if current < 0 {
                format!("-{:0width$}", current.unsigned_abs(), width = width.saturating_sub(1))
            } else {
                format!("{:0width$}", current, width = width)
            };

            values.push(formatted.chars().collect());

            if current == to {
                break;
            }

            let next = if to > from {current + step as i64} else {current - step as i64};
            if (to > from && next > to) || (to < from && next < to) {
                break;
            }

            current = next;
        }

        return Some(values);
    }

    let as_char = |text: &str| {
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_ascii_digit() => Some(c),
            _ => None,
        }
    };

    if let (Some(from), Some(to)) = (as_char(parts[0]), as_char(parts[1])) {
        let (from, to) = (from as u32, to as u32);
        let mut values = vec![];
        let mut current = from;

        loop {
            if let Some(c) = char::from_u32(current) {
                values.push(vec![c]);
            }

            if current == to {
                break;
            }

            let next = if to > from {current + step as u32} else {current.saturating_sub(step as u32)};
            if (to > from && next > to) || (to < from && (next < to || current < step as u32)) {
                break;
            }

            current = next;
        }

        return Some(values);
    }

    None
}

fn expand_sequence(chars: &[char]) -> Vec<Vec<char>> {
    let mut index = 0;

    while index < chars.len() {
        match chars[index] {
            '\\' => {
                index += 2;
                continue;
            },

            '{' => {
                let is_dollar = index > 0 && chars[index - 1] == '$';

                if let Some((end, commas)) = find_brace_group(chars, index) {
                    let prefix = &chars[..index];
                    let suffix_expansions = expand_sequence(&chars[end + 1..]);

                    let alternatives: Option<Vec<Vec<char>>> = if is_dollar {
                        None
                    } else if !commas.is_empty() {
                        let mut bounds = vec![index];
                        bounds.extend(commas.iter().copied());
                        bounds.push(end);

                        let mut alternatives = vec![];
                        for window in bounds.windows(2) {
                            alternatives.extend(expand_sequence(&chars[window[0] + 1..window[1]]));
                        }

                        Some(alternatives)
                    } else {
                        expand_range(&chars[index + 1..end])
                    };

                    if let Some(alternatives) = alternatives {
                        let mut results = vec![];

                        for alternative in &alternatives {
                            for suffix in &suffix_expansions {
                                let mut result = prefix.to_vec();
                                result.extend_from_slice(alternative);
                                result.extend_from_slice(suffix);
                                results.push(result);
                            }
                        }

                        return results;
                    }

                    // Invalid brace, keep it literal and look for valid braces inside and after it
                    let mut results = vec![];
                    for inner in expand_sequence(&chars[index + 1..end]) {
                        for suffix in &suffix_expansions {
                            let mut result = chars[..=index].to_vec();
                            result.extend_from_slice(&inner);
                            result.push('}');
                            result.extend_from_slice(suffix);
                            results.push(result);
                        }
                    }

                    return results;
                }
            },

            _ => {},
        }

        index += 1;
    }

    vec![chars.to_vec()]
}

#[derive(Debug, Clone)]
enum ClassItem {
    Char(char),
    Range(char, char),
    Posix(&'static str),
}

#[derive(Debug, Clone, Copy)]
enum ExtglobKind {
    At,
    Star,
    Plus,
    Qmark,
    Negate,
}

#[derive(Debug, Clone)]
enum Token {
    Literal(char),
    Star,
    Qmark,
    Class {
        negated: bool,
        items: Vec<ClassItem>,
        /// Bracket expressions without any special character also match
        /// themselves literally (`[ab]` matches `a`, `b`, and `[ab]`)
        literal: Option<String>,
    },
    Extglob {
        kind: ExtglobKind,
        alternatives: Vec<Vec<Token>>,
        has_star: bool,
        /// The raw text following the group within the segment
        rest: String,
    },
}

fn parse_class(chars: &[char], start: usize) -> Option<(Token, usize)> {
    let mut index = start + 1;
    let mut negated = false;

    if matches!(chars.get(index), Some('!' | '^')) {
        negated = true;
        index += 1;
    }

    let content_start = index;

    let mut items = vec![];
    let mut first = true;

    loop {
        let c = *chars.get(index)?;

        if c == ']' && !first {
            let content: String = chars[content_start..index].iter().collect();

            let literal = (!negated && !content.chars().any(|c| "-*+?.^${}(|)[]\\".contains(c)))
                .then(|| format!("[{}]", content));

            return Some((Token::Class {negated, items, literal}, index + 1));
        }

        first = false;

        if c == '[' && chars.get(index + 1) == Some(&':') {
            let rest: String = chars[index + 2..].iter().collect();

            if let Some(name) = POSIX_CLASSES.iter().find(|name| rest.starts_with(&format!("{}:]", name))) {
                items.push(ClassItem::Posix(name));
                index += name.len() + 4;
                continue;
            }
        }

        let c = if c == '\\' && index + 1 < chars.len() {
            index += 1;
            chars[index]
        } else {
            c
        };

        index += 1;

        if chars.get(index) == Some(&'-') && chars.get(index + 1).is_some_and(|c| *c != ']') {
            let mut end = chars[index + 1];
            index += 2;

            if end == '\\' && index < chars.len() {
                end = chars[index];
                index += 1;
            }

            items.push(ClassItem::Range(c, end));
            continue;
        }

        items.push(ClassItem::Char(c));
    }
}

fn find_closing_paren(chars: &[char], start: usize) -> Option<usize> {
    let mut depth = 0;
    let mut index = start;

    while index < chars.len() {
        match chars[index] {
            '\\' => index += 1,
            '(' => depth += 1,
            ')' => {
                depth -= 1;

                if depth == 0 {
                    return Some(index);
                }
            },
            _ => {},
        }

        index += 1;
    }

    None
}

/// Splits the given text on the `|` characters that aren't nested within
/// parentheses or brackets.
fn split_top_level(chars: &[char], separator: char) -> Vec<&[char]> {
    let mut parts = vec![];
    let mut depth = 0;
    let mut last = 0;
    let mut index = 0;

    while index < chars.len() {
        match chars[index] {
            '\\' => index += 1,
            '(' => depth += 1,
            ')' => depth -= 1,
            '[' => {
                if let Some(end) = chars[index + 1..].iter().position(|c| *c == ']') {
                    index += end + 1;
                }
            },
            c if c == separator && depth == 0 => {
                parts.push(&chars[last..index]);
                last = index + 1;
            },
            _ => {},
        }

        index += 1;
    }

    parts.push(&chars[last..]);
    parts
}

fn tokenize(chars: &[char]) -> Vec<Token> {
    let mut tokens = vec![];
    let mut index = 0;

    while index < chars.len() {
        let c = chars[index];

        let extglob_kind = match c {
            '@' => Some(ExtglobKind::At),
            '*' => Some(ExtglobKind::Star),
            '+' => Some(ExtglobKind::Plus),
            '?' => Some(ExtglobKind::Qmark),
            '!' => Some(ExtglobKind::Negate),
            '(' => Some(ExtglobKind::At),
            _ => None,
        };

        if let Some(kind) = extglob_kind {
            let paren_index = if c == '(' {index} else {index + 1};

            if chars.get(paren_index) == Some(&'(')
                && let Some(end) = find_closing_paren(chars, paren_index) {
                    let inner = &chars[paren_index + 1..end];

                    let alternatives = split_top_level(inner, '|').into_iter()
                        .map(tokenize)
                        .collect();

                    tokens.push(Token::Extglob {
                        kind,
                        alternatives,
                        has_star: inner.contains(&'*'),
                        rest: chars[end + 1..].iter().collect(),
                    });

                    index = end + 1;
                    continue;
                }
        }

        match c {
            '\\' => {
                match chars.get(index + 1) {
                    Some(next) => {
                        tokens.push(Token::Literal(*next));
                        index += 2;
                    },

                    None => {
                        tokens.push(Token::Literal('\\'));
                        index += 1;
                    },
                }
            },

            '*' => {
                if !matches!(tokens.last(), Some(Token::Star)) {
                    tokens.push(Token::Star);
                }

                index += 1;
            },

            '?' => {
                tokens.push(Token::Qmark);
                index += 1;
            },

            '[' => {
                match parse_class(chars, index) {
                    Some((token, next)) => {
                        tokens.push(token);
                        index = next;
                    },

                    None => {
                        tokens.push(Token::Literal('['));
                        index += 1;
                    },
                }
            },

            c => {
                tokens.push(Token::Literal(c));
                index += 1;
            },
        }
    }

    tokens
}

fn escape_class_char(c: char) -> String {
    match c {
        '\\' | ']' | '[' | '^' | '-' | '&' | '~' => format!("\\{}", c),
        c => c.to_string(),
    }
}

fn posix_class_source(name: &str) -> &'static str {
    match name {
        "alnum" => "a-zA-Z0-9",
        "alpha" => "a-zA-Z",
        "ascii" => "\\x00-\\x7F",
        "blank" => " \\t",
        "cntrl" => "\\x00-\\x1F\\x7F",
        "digit" => "0-9",
        "graph" => "\\x21-\\x7E",
        "lower" => "a-z",
        "print" => "\\x20-\\x7E ",
        "punct" => "\\-!\"#$%&'()\\*+,./:;<=>?@\\[\\\\\\]^_`{|}~",
        "space" => " \\t\\r\\n\\x0B\\f",
        "upper" => "A-Z",
        "word" => "A-Za-z0-9_",
        "xdigit" => "A-Fa-f0-9",
        _ => "",
    }
}

fn is_simple_extension(text: &str) -> bool {
    let mut chars = text.chars();

    chars.next() == Some('.')
        && text.len() > 1
        && chars.all(|c| c != '\\' && c != '/' && c != '.')
}

/// Compiles a list of tokens into a regular expression, using the same
/// semantics as picomatch (with the options fast-glob uses).
fn compile_tokens(tokens: &[Token], at_start: bool, rest_of_pattern: &str) -> String {
    let mut out = String::new();

    for (index, token) in tokens.iter().enumerate() {
        let is_first = at_start && index == 0;

        match token {
            Token::Literal(c) => {
                out.push_str(&fancy_regex::escape(&c.to_string()));
            },

            Token::Star => {
                // Stars don't match dotfiles unless the dot is explicit
                if is_first {
                    out.push_str("(?!\\.)");
                }

                out.push_str("[^/]*?");
            },

            Token::Qmark => {
                out.push_str(if is_first {"[^/.]"} else {"[^/]"});
            },

            Token::Class {negated, items, literal} => {
                let mut class = String::from("[");

                if *negated {
                    class.push('^');
                }

                for item in items {
                    match item {
                        ClassItem::Char(c) => class.push_str(&escape_class_char(*c)),
                        ClassItem::Range(a, b) => class.push_str(&format!("{}-{}", escape_class_char(*a), escape_class_char(*b))),
                        ClassItem::Posix(name) => class.push_str(posix_class_source(name)),
                    }
                }

                if *negated {
                    class.push('/');
                }

                class.push(']');

                match literal {
                    Some(literal) => out.push_str(&format!("(?:{}|{})", fancy_regex::escape(literal), class)),
                    None => out.push_str(&class),
                }
            },

            Token::Extglob {kind, alternatives, has_star, rest} => {
                let rest = format!("{}{}", rest, rest_of_pattern);
                let inner_rest = format!("){}", rest);

                let inner = alternatives.iter()
                    .map(|alternative| compile_tokens(alternative, false, &inner_rest))
                    .collect::<Vec<_>>()
                    .join("|");

                // Repeating an empty group isn't allowed by the regex engine
                let kind = match kind {
                    ExtglobKind::Star | ExtglobKind::Plus | ExtglobKind::Qmark if inner.is_empty() => &ExtglobKind::At,
                    kind => kind,
                };

                match kind {
                    ExtglobKind::At => out.push_str(&format!("(?:{})", inner)),
                    ExtglobKind::Star => out.push_str(&format!("(?:{})*", inner)),
                    ExtglobKind::Plus => out.push_str(&format!("(?:{})+", inner)),
                    ExtglobKind::Qmark => out.push_str(&format!("(?:{})?", inner)),

                    // At the end of a pattern, `!(foo)` matches anything but `foo`;
                    // otherwise it matches anything that doesn't start with `foo`
                    ExtglobKind::Negate => {
                        if rest.chars().all(|c| c == ')') {
                            out.push_str(&format!("(?:(?!(?:{})$)[^/]*?)", inner));
                        } else if *has_star && is_simple_extension(&rest) {
                            let extension = compile_tokens(&tokenize(&rest.chars().collect::<Vec<_>>()), false, "");
                            out.push_str(&format!("(?:(?!(?:{}){})[^/]*?)", inner, extension));
                        } else {
                            out.push_str(&format!("(?:(?!(?:{}))[^/]*?)", inner));
                        }
                    },
                }
            },
        }
    }

    out
}

#[derive(Debug)]
enum Segment {
    Globstar,
    /// A segment starting with `**` followed by something else (`**.js`);
    /// micromatch treats it as a globstar crossing directories, so we make
    /// it equivalent to `**/*.js`
    GlobstarPrefix(Regex),
    Pattern(Regex),
}

fn is_dynamic_segment(segment: &str) -> bool {
    let chars: Vec<char> = segment.chars().collect();
    scan(&chars).is_glob || segment.contains('\\')
}

fn compile_segment(segment: &str, rest_of_pattern: &str) -> Option<Segment> {
    if segment == "**" {
        return Some(Segment::Globstar);
    }

    if let Some(rest) = segment.strip_prefix("**")
        && !rest.starts_with('*') && !rest.starts_with('(') {
            let tokens = tokenize(&format!("*{}", rest).chars().collect::<Vec<_>>());
            let source = format!("^(?:{})$", compile_tokens(&tokens, true, rest_of_pattern));

            return Regex::new(&source).ok().map(Segment::GlobstarPrefix);
        }

    let tokens = tokenize(&segment.chars().collect::<Vec<_>>());
    let source = format!("^(?:{})$", compile_tokens(&tokens, true, rest_of_pattern));

    Regex::new(&source).ok().map(Segment::Pattern)
}

/// Splits a pattern on the slashes that aren't part of a bracket expression
/// or of a group.
fn split_segments(pattern: &str) -> Vec<String> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut segments = vec![];
    let mut current = String::new();
    let mut depth = 0;
    let mut index = 0;

    while index < chars.len() {
        let c = chars[index];

        match c {
            '\\' => {
                current.push(c);

                if let Some(next) = chars.get(index + 1) {
                    current.push(*next);
                    index += 1;
                }
            },

            '[' if depth == 0 => {
                match chars[index + 1..].iter().position(|c| *c == ']' || *c == '/') {
                    Some(end) if chars[index + 1 + end] == ']' => {
                        current.extend(&chars[index..index + end + 2]);
                        index += end + 1;
                    },

                    _ => current.push(c),
                }
            },

            '(' => {
                depth += 1;
                current.push(c);
            },

            ')' => {
                depth -= 1;
                current.push(c);
            },

            '/' if depth == 0 => {
                segments.push(std::mem::take(&mut current));
            },

            c => {
                current.push(c);
            },
        }

        index += 1;
    }

    segments.push(current);
    segments
}

/// Removes the sequences of two or more consecutive slashes, except at the
/// beginning of the string (which may be an UNC path).
fn collapse_duplicate_slashes(pattern: &str) -> String {
    let leading = pattern.len() - pattern.trim_start_matches('/').len();
    let (head, tail) = pattern.split_at(leading.min(2));

    let mut result = head.to_string();
    let mut previous_slash = head.ends_with('/');

    for c in tail.chars() {
        if c == '/' && previous_slash {
            continue;
        }

        previous_slash = c == '/';
        result.push(c);
    }

    result
}

fn is_dir(path: &Path) -> bool {
    fs::metadata(path).map(|metadata| metadata.is_dir()).unwrap_or(false)
}

fn read_dir_names(path: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(path) else {
        return vec![];
    };

    entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

struct Walker {
    results: BTreeSet<String>,
    only_dirs: bool,
    ancestors: Vec<PathBuf>,
}

impl Walker {
    fn emit(&mut self, prefix: &str, name: &str) {
        self.results.insert(format!("{}{}", prefix, name));
    }

    /// Calls the callback within the given directory, unless it would cause
    /// a symlink loop.
    fn enter(&mut self, dir: &Path, callback: impl FnOnce(&mut Self)) {
        let Some(canonical) = fs::canonicalize(dir).ok() else {
            return;
        };

        if self.ancestors.contains(&canonical) {
            return;
        }

        self.ancestors.push(canonical);
        callback(self);
        self.ancestors.pop();
    }

    fn walk(&mut self, dir: &Path, prefix: &str, segments: &[Segment]) {
        let is_last = segments.len() == 1;

        match &segments[0] {
            Segment::Globstar => {
                if !is_last {
                    self.walk(dir, prefix, &segments[1..]);
                }

                for name in read_dir_names(dir) {
                    if name.starts_with('.') {
                        continue;
                    }

                    let path = dir.join(&name);
                    let path_is_dir = is_dir(&path);

                    if is_last && (!self.only_dirs || path_is_dir) {
                        self.emit(prefix, &name);
                    }

                    if path_is_dir {
                        self.enter(&path, |walker| {
                            walker.walk(&path, &format!("{}{}/", prefix, name), segments);
                        });
                    }
                }
            },

            Segment::GlobstarPrefix(tail) => {
                for name in read_dir_names(dir) {
                    let path = dir.join(&name);
                    let path_is_dir = is_dir(&path);

                    if tail.is_match(&name).unwrap_or(false) {
                        if is_last {
                            if !self.only_dirs || path_is_dir {
                                self.emit(prefix, &name);
                            }
                        } else if path_is_dir {
                            self.enter(&path, |walker| {
                                walker.walk(&path, &format!("{}{}/", prefix, name), &segments[1..]);
                            });
                        }
                    }

                    if path_is_dir && !name.starts_with('.') {
                        self.enter(&path, |walker| {
                            walker.walk(&path, &format!("{}{}/", prefix, name), segments);
                        });
                    }
                }
            },

            Segment::Pattern(regex) => {
                let is_followed_by_trailing_globstar = segments.len() == 2
                    && matches!(segments[1], Segment::Globstar);

                for name in read_dir_names(dir) {
                    if !regex.is_match(&name).unwrap_or(false) {
                        continue;
                    }

                    let path = dir.join(&name);

                    if is_last {
                        if !self.only_dirs || is_dir(&path) {
                            self.emit(prefix, &name);
                        }
                    } else if is_dir(&path) {
                        // A trailing globstar may match zero segments (`foo*/**` matches `foobar`)
                        if is_followed_by_trailing_globstar {
                            self.emit(prefix, &name);
                        }

                        self.enter(&path, |walker| {
                            walker.walk(&path, &format!("{}{}/", prefix, name), &segments[1..]);
                        });
                    }
                }
            },
        }
    }

    fn match_pattern(&mut self, pattern: &str, cwd: &Path) {
        let pattern = collapse_duplicate_slashes(pattern);
        let mut segments = split_segments(&pattern);

        let is_absolute = segments.len() > 1 && segments[0].is_empty();

        self.only_dirs = segments.len() > 1 && segments.last().is_some_and(|segment| segment.is_empty());
        if self.only_dirs {
            segments.pop();
        }

        let Some(first_dynamic) = segments.iter().position(|segment| is_dynamic_segment(segment)) else {
            // Static patterns are returned as-is, provided they exist
            if fs::symlink_metadata(cwd.join(&pattern)).is_ok() {
                self.results.insert(pattern);
            }

            return;
        };

        let base_segments = &segments[..first_dynamic];
        let base = base_segments.join("/");

        let (base_path, prefix) = if is_absolute && base.is_empty() {
            (PathBuf::from("/"), "/".to_string())
        } else if base_segments.iter().all(|segment| segment == ".") {
            (cwd.to_path_buf(), String::new())
        } else {
            (cwd.join(&base), format!("{}/", base))
        };

        let remaining = &segments[first_dynamic..];
        let mut compiled_segments = vec![];

        for (index, segment) in remaining.iter().enumerate() {
            let rest_of_pattern = remaining[index + 1..].iter()
                .map(|segment| format!("/{}", segment))
                .collect::<String>();

            match compile_segment(segment, &rest_of_pattern) {
                Some(segment) => compiled_segments.push(segment),
                None => return,
            }
        }

        // Consecutive globstars are equivalent to a single one
        compiled_segments.dedup_by(|a, b| matches!((a, b), (Segment::Globstar, Segment::Globstar)));

        if is_dir(&base_path) {
            self.enter(&base_path, |walker| {
                walker.walk(&base_path, &prefix, &compiled_segments);
            });
        }
    }
}

/// Mirrors picomatch, which only escapes the `|` characters when the pattern
/// is simple enough; otherwise they act as alternations.
fn split_pipe_alternatives(pattern: &str) -> Vec<String> {
    let chars: Vec<char> = pattern.chars().collect();

    let is_simple = !chars.iter().any(|c| matches!(c, '/' | '(' | ')' | '[' | ']' | '{' | '}' | '"'))
        && !matches!(chars.first(), Some('*' | '!'));

    if is_simple {
        return vec![pattern.to_string()];
    }

    split_top_level(&chars, '|').into_iter()
        .filter(|alternative| !alternative.is_empty())
        .map(|alternative| alternative.iter().collect())
        .collect()
}

/// Returns the paths matching the given pattern, relative to `cwd` (unless the
/// pattern is absolute), sorted.
pub fn match_pattern(pattern: &str, cwd: &Path) -> Vec<String> {
    // Negative patterns are ignore patterns for fast-glob; since we only
    // have one pattern, nothing can match
    if pattern.starts_with('!') && !pattern.starts_with("!(") {
        return vec![];
    }

    let mut walker = Walker {
        results: BTreeSet::new(),
        only_dirs: false,
        ancestors: vec![],
    };

    for expanded in expand_braces(pattern) {
        // Brace expansions may generate empty patterns (`{a,}`)
        if expanded.is_empty() {
            continue;
        }

        for alternative in split_pipe_alternatives(&expanded) {
            walker.match_pattern(&alternative, cwd);
        }
    }

    let mut results: Vec<String> = walker.results.into_iter().collect();
    results.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_detection() {
        let cases = [
            ("*", true),
            ("{a}*", false),
            ("[*", false),
            ("*]", false),
            ("*)", false),
            ("foo(", false),
            ("a|b*", true),
            ("{a,b", false),
            ("*{", false),
            ("$(foo)*", true),
            ("*.js}", true),
            ("${A:-*.js}", false),
            ("[[:alpha:]]", true),
            ("a{b,c}d", true),
            ("!(foo)", true),
            ("[]]", false),
            ("*[]", false),
            ("(", false),
            ("()", true),
            ("foo", false),
            ("foo.js", false),
            ("**/*.js", true),
            ("src/**", true),
            ("{a,b}.js", true),
            ("{1..3}", true),
        ];

        for (pattern, expected) in cases {
            assert_eq!(is_glob_pattern(pattern), expected, "{}", pattern);
        }
    }

    #[test]
    fn brace_expansion() {
        assert_eq!(expand_braces("a{b,c}d"), vec!["abd", "acd"]);
        assert_eq!(expand_braces("{a,{b,c}}"), vec!["a", "b", "c"]);
        assert_eq!(expand_braces("{1..3}"), vec!["1", "2", "3"]);
        assert_eq!(expand_braces("{a..c}x"), vec!["ax", "bx", "cx"]);
        assert_eq!(expand_braces("{01..03}"), vec!["01", "02", "03"]);
        assert_eq!(expand_braces("{1..7..3}"), vec!["1", "4", "7"]);
        assert_eq!(expand_braces("{a}"), vec!["{a}"]);
        assert_eq!(expand_braces("${a,b}"), vec!["${a,b}"]);
        assert_eq!(expand_braces("{a,b}{c,d}"), vec!["ac", "ad", "bc", "bd"]);
        assert_eq!(expand_braces("{a,}"), vec!["a", ""]);
        assert_eq!(expand_braces("\\{a,b}"), vec!["\\{a,b}"]);
    }
}
