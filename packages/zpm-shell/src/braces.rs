//! Port of the compilation step of `braces` (3.0.3), which micromatch applies
//! to a pattern before parsing it, along with the parts of `fill-range`
//! (7.1.1) and `to-regex-range` (5.0.1) it uses to compile ranges.
//!
//! We only use it to tell whether micromatch would accept a pattern, so it
//! only supports the options micromatch gets from the Berry shell, but it
//! otherwise follows the JavaScript code closely, quirks included (string
//! lengths are counted in UTF-16 code units, missing values are formatted as
//! `undefined`, ...).

use crate::stringify::format_number;
use crate::utils::{is_js_whitespace, js_number};

/// Returned when the JavaScript code would throw.
#[derive(Debug)]
pub struct Throw;

const MAX_LENGTH: usize = 10000;

/// Ranges with more items than that would take forever to compile in
/// JavaScript; past that point we only make sure that the output keeps the
/// same shape.
const MAX_RANGE_ITEMS: usize = 10000;

fn js_length(text: &str) -> usize {
    text.encode_utf16().count()
}

fn is_js_integer(value: f64) -> bool {
    value.is_finite() && value.trunc() == value
}

/// `Number.isInteger(+value)`
fn is_integer_string(value: &str) -> bool {
    is_js_integer(js_number(value))
}

fn from_char_code(code: u16) -> char {
    char::from_u32(code as u32).unwrap_or(char::REPLACEMENT_CHARACTER)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Root,
    Bos,
    Text,
    Comma,
    Dot,
    Range,
    Open,
    Close,
    Brace,
    Paren,
}

#[derive(Debug)]
struct Node {
    kind: Kind,
    value: Option<String>,
    nodes: Option<Vec<usize>>,
    prev: Option<usize>,
    invalid: bool,
    is_open: bool,
    is_close: bool,

    // Only set on braces
    close: bool,
    dollar: bool,
    commas: Option<i64>,
    ranges: Option<i64>,
}

impl Node {
    fn new(kind: Kind, value: Option<&str>) -> Node {
        Node {
            kind,
            value: value.map(str::to_string),
            nodes: None,
            prev: None,
            invalid: false,
            is_open: false,
            is_close: false,
            close: false,
            dollar: false,
            commas: None,
            ranges: None,
        }
    }

    fn text(value: &str) -> Node {
        Node::new(Kind::Text, Some(value))
    }

    fn block(kind: Kind) -> Node {
        Node {
            nodes: Some(vec![]),
            ..Node::new(kind, None)
        }
    }

    /// Whether `node.value` is truthy
    fn has_value(&self) -> bool {
        self.value.as_ref().is_some_and(|value| !value.is_empty())
    }
}

/// `target.value += text`
fn append_value(target: &mut Option<String>, text: &str) {
    match target {
        Some(value) => value.push_str(text),
        None => *target = Some(format!("undefined{}", text)),
    }
}

struct Ast {
    nodes: Vec<Node>,
}

impl Ast {
    fn children(&self, id: usize) -> &Vec<usize> {
        self.nodes[id].nodes.as_ref().unwrap()
    }

    fn children_mut(&mut self, id: usize) -> &mut Vec<usize> {
        self.nodes[id].nodes.as_mut().unwrap()
    }
}

fn parse(input: &[char]) -> Result<Ast, Throw> {
    if js_length(&input.iter().collect::<String>()) > MAX_LENGTH {
        return Err(Throw);
    }

    let mut ast = Ast {nodes: vec![Node::block(Kind::Root)]};
    let mut stack = vec![0];
    let mut block = 0;
    let mut prev = 0;
    let mut depth = 0;
    let mut index = 0;

    let push = |ast: &mut Ast, block: usize, prev: &mut usize, mut node: Node| -> Option<usize> {
        if node.kind == Kind::Text && ast.nodes[*prev].kind == Kind::Dot {
            ast.nodes[*prev].kind = Kind::Text;
        }

        if ast.nodes[*prev].kind == Kind::Text && node.kind == Kind::Text {
            append_value(&mut ast.nodes[*prev].value, node.value.as_deref().unwrap_or("undefined"));
            return None;
        }

        let id = ast.nodes.len();
        node.prev = Some(*prev);

        ast.nodes.push(node);
        ast.children_mut(block).push(id);

        *prev = id;
        Some(id)
    };

    push(&mut ast, block, &mut prev, Node::new(Kind::Bos, None));

    while index < input.len() {
        block = *stack.last().unwrap();

        let value = input[index];
        index += 1;

        match value {
            '\u{feff}' | '\u{a0}' => {},

            '\\' => {
                let text = match input.get(index) {
                    Some(c) => c.to_string(),
                    None => "undefined".to_string(),
                };

                index += 1;
                push(&mut ast, block, &mut prev, Node::text(&text));
            },

            ']' => {
                push(&mut ast, block, &mut prev, Node::text("\\]"));
            },

            '[' => {
                let mut text = String::from("[");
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
                        match input.get(index) {
                            Some(c) => text.push(*c),
                            None => text.push_str("undefined"),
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

                push(&mut ast, block, &mut prev, Node::text(&text));
            },

            '(' => {
                let paren = push(&mut ast, block, &mut prev, Node::block(Kind::Paren)).unwrap();
                stack.push(paren);

                push(&mut ast, paren, &mut prev, Node::text("("));
            },

            ')' => {
                if ast.nodes[block].kind != Kind::Paren {
                    push(&mut ast, block, &mut prev, Node::text(")"));
                    continue;
                }

                let paren = stack.pop().unwrap();
                push(&mut ast, paren, &mut prev, Node::text(")"));
            },

            // Quoted sections are kept as text, without their quotes
            '"' | '\'' | '`' => {
                let mut text = String::new();

                while index < input.len() {
                    let next = input[index];
                    index += 1;

                    if next == '\\' {
                        text.push('\\');

                        match input.get(index) {
                            Some(c) => text.push(*c),
                            None => text.push_str("undefined"),
                        }

                        index += 1;
                        continue;
                    }

                    if next == value {
                        break;
                    }

                    text.push(next);
                }

                push(&mut ast, block, &mut prev, Node::text(&text));
            },

            '{' => {
                depth += 1;

                // Braces nested within `${...}` aren't expanded either
                let dollar = ast.nodes[prev].value.as_ref().is_some_and(|value| value.ends_with('$'))
                    || ast.nodes[block].dollar;

                let brace = push(&mut ast, block, &mut prev, Node {
                    dollar,
                    commas: Some(0),
                    ranges: Some(0),
                    ..Node::block(Kind::Brace)
                }).unwrap();

                stack.push(brace);
                push(&mut ast, brace, &mut prev, Node::new(Kind::Open, Some("{")));
            },

            '}' => {
                if ast.nodes[block].kind != Kind::Brace {
                    push(&mut ast, block, &mut prev, Node::text("}"));
                    continue;
                }

                let brace = stack.pop().unwrap();
                ast.nodes[brace].close = true;

                push(&mut ast, brace, &mut prev, Node::new(Kind::Close, Some("}")));
                depth -= 1;
            },

            ',' if depth > 0 => {
                if ast.nodes[block].ranges.is_some_and(|ranges| ranges > 0) {
                    ast.nodes[block].ranges = Some(0);

                    let mut children = std::mem::take(ast.children_mut(block));
                    let open = children.remove(0);
                    *ast.children_mut(block) = children;

                    let text = stringify(&ast, block);

                    let id = ast.nodes.len();
                    ast.nodes.push(Node::text(&text));
                    *ast.children_mut(block) = vec![open, id];
                }

                push(&mut ast, block, &mut prev, Node::new(Kind::Comma, Some(",")));

                if let Some(commas) = &mut ast.nodes[block].commas {
                    *commas += 1;
                }
            },

            '.' if depth > 0 && ast.nodes[block].commas == Some(0) => {
                if ast.children(block).is_empty() {
                    push(&mut ast, block, &mut prev, Node::text("."));
                    continue;
                }

                if ast.nodes[prev].kind == Kind::Dot {
                    append_value(&mut ast.nodes[prev].value, ".");
                    ast.nodes[prev].kind = Kind::Range;

                    let siblings = ast.children(block).len();
                    if siblings != 3 && siblings != 5 {
                        ast.nodes[block].invalid = true;
                        ast.nodes[block].ranges = Some(0);
                        ast.nodes[prev].kind = Kind::Text;
                        continue;
                    }

                    if let Some(ranges) = &mut ast.nodes[block].ranges {
                        *ranges += 1;
                    }

                    continue;
                }

                if ast.nodes[prev].kind == Kind::Range {
                    ast.children_mut(block).pop();

                    let before = *ast.children(block).last().unwrap();
                    let text = format!("{}.", ast.nodes[prev].value.as_deref().unwrap_or("undefined"));
                    append_value(&mut ast.nodes[before].value, &text);

                    prev = before;

                    if let Some(ranges) = &mut ast.nodes[block].ranges {
                        *ranges -= 1;
                    }

                    continue;
                }

                push(&mut ast, block, &mut prev, Node::new(Kind::Dot, Some(".")));
            },

            c => {
                push(&mut ast, block, &mut prev, Node::text(&c.to_string()));
            },
        }
    }

    // Imbalanced braces and parentheses are replaced by their content
    while let Some(block) = stack.pop() {
        if ast.nodes[block].kind == Kind::Root {
            break;
        }

        for child in ast.children(block).clone() {
            let node = &mut ast.nodes[child];

            if node.nodes.is_none() {
                node.is_open |= node.kind == Kind::Open;
                node.is_close |= node.kind == Kind::Close;
                node.kind = Kind::Text;
                node.invalid = true;
            }
        }

        let parent = *stack.last().unwrap();
        let children = ast.children(block).clone();

        let position = ast.children(parent).iter().position(|id| *id == block).unwrap();
        ast.children_mut(parent).splice(position..position + 1, children);
    }

    Ok(ast)
}

fn stringify(ast: &Ast, id: usize) -> String {
    let node = &ast.nodes[id];

    if node.has_value() {
        return node.value.clone().unwrap();
    }

    let mut output = String::new();

    if let Some(children) = &node.nodes {
        for child in children {
            output.push_str(&stringify(ast, *child));
        }
    }

    output
}

fn is_invalid_brace(node: &Node) -> bool {
    if node.kind != Kind::Brace {
        return false;
    }

    if node.invalid || node.dollar {
        return true;
    }

    // `block.commas >> 0 + block.ranges >> 0`, which actually shifts the
    // commas by the number of ranges
    let commas = node.commas.unwrap_or(0) as i32;
    let ranges = node.ranges.unwrap_or(0) as u32;

    if commas >> (ranges & 31) == 0 {
        return true;
    }

    !node.close
}

fn compile_node(ast: &Ast, id: usize, parent: Option<usize>) -> Result<String, Throw> {
    let invalid = parent.is_some_and(|parent| is_invalid_brace(&ast.nodes[parent]));
    let node = &ast.nodes[id];

    if node.is_open || node.is_close {
        return Ok(node.value.clone().unwrap());
    }

    match node.kind {
        Kind::Open => {
            return Ok(if invalid {node.value.clone().unwrap()} else {"(".to_string()});
        },

        Kind::Close => {
            return Ok(if invalid {node.value.clone().unwrap()} else {")".to_string()});
        },

        Kind::Comma => {
            let after_comma = node.prev.is_some_and(|prev| ast.nodes[prev].kind == Kind::Comma);

            return Ok(match (after_comma, invalid) {
                (true, _) => String::new(),
                (false, true) => node.value.clone().unwrap(),
                (false, false) => "|".to_string(),
            });
        },

        _ => {},
    }

    if node.has_value() {
        return Ok(node.value.clone().unwrap());
    }

    if let Some(children) = &node.nodes {
        if node.ranges.is_some_and(|ranges| ranges > 0) {
            let args: Vec<&str> = children.iter()
                .filter(|child| ast.nodes[**child].kind == Kind::Text)
                .map(|child| ast.nodes[*child].value.as_deref().unwrap_or("undefined"))
                .collect();

            let range = fill(&args)?;

            if range.length() != 0 {
                return Ok(match args.len() > 1 && range.length() > 1 {
                    true => format!("({})", range.to_js_string()),
                    false => range.to_js_string(),
                });
            }
        }

        let mut output = String::new();

        for child in children {
            output.push_str(&compile_node(ast, *child, Some(id))?);
        }

        return Ok(output);
    }

    Ok(String::new())
}

/// Compiles the braces of a pattern into the string micromatch then parses
/// (`braces(pattern)` without the `expand` option).
pub fn compile(input: &str) -> Result<String, Throw> {
    if input.is_empty() || js_length(input) < 3 {
        return Ok(input.to_string());
    }

    let chars: Vec<char> = input.chars().collect();
    let ast = parse(&chars)?;

    compile_node(&ast, 0, None)
}

/// The result of `fill-range`: a regular expression source when compiling a
/// range, or an array of values otherwise.
enum Fill {
    String(String),
    Array(Vec<String>),
}

impl Fill {
    fn length(&self) -> usize {
        match self {
            Fill::String(text) => js_length(text),
            Fill::Array(values) => values.len(),
        }
    }

    fn to_js_string(&self) -> String {
        match self {
            Fill::String(text) => text.clone(),
            Fill::Array(values) => values.join(","),
        }
    }
}

/// `fill(...args, {wrap: false, toRegex: true, strictZeros: true})`
fn fill(args: &[&str]) -> Result<Fill, Throw> {
    if args.len() < 2 {
        return Ok(Fill::Array(vec![]));
    }

    let (start, end) = (args[0], args[1]);

    if start.is_empty() || end.is_empty() {
        return Ok(Fill::Array(vec![]));
    }

    // With four arguments or more, the last ones aren't the options anymore
    let to_regex = args.len() <= 3;

    let step = match args.get(2) {
        Some(step) if !step.is_empty() => {
            if !is_integer_string(step) {
                return Ok(Fill::Array(vec![]));
            }

            step
        },

        _ => "1",
    };

    if is_integer_string(start) && is_integer_string(end) {
        return fill_numbers(start, end, step, to_regex);
    }

    Ok(fill_letters(start, end, js_number(step).abs().max(1.0), to_regex))
}

fn has_leading_zeros(input: &str) -> bool {
    let value = input.strip_prefix('-').unwrap_or(input);
    value != "0" && value.starts_with('0')
}

fn to_max_len(input: &str, max_len: usize) -> String {
    let (negative, mut input) = match input.strip_prefix('-') {
        Some(rest) => (true, rest.to_string()),
        None => (false, input.to_string()),
    };

    let max_len = match negative {
        true => max_len as i64 - 1,
        false => max_len as i64,
    };

    while (js_length(&input) as i64) < max_len {
        input.insert(0, '0');
    }

    match negative {
        true => format!("-{}", input),
        false => input,
    }
}

fn pad(input: String, max_len: usize) -> String {
    if max_len == 0 {
        return input;
    }

    let (dash, input) = match input.strip_prefix('-') {
        Some(rest) => ("-", rest.to_string()),
        None => ("", input),
    };

    let target = if dash.is_empty() {max_len} else {max_len.saturating_sub(1)};
    let padding = target.saturating_sub(js_length(&input));

    format!("{}{}{}", dash, "0".repeat(padding), input)
}

fn fill_numbers(start: &str, end: &str, step: &str, to_regex: bool) -> Result<Fill, Throw> {
    let mut a = js_number(start) + 0.0;
    let b = js_number(end) + 0.0;

    if !is_js_integer(a) || !is_js_integer(b) {
        return Ok(Fill::Array(vec![]));
    }

    let descending = a > b;
    let step_value = js_number(step).abs().max(1.0);

    let padded = has_leading_zeros(start) || has_leading_zeros(end) || has_leading_zeros(step);
    let max_len = match padded {
        true => js_length(start).max(js_length(end)).max(js_length(step)),
        false => 0,
    };

    if to_regex && step_value == 1.0 {
        return to_regex_range(&to_max_len(start, max_len), &to_max_len(end, max_len)).map(Fill::String);
    }

    let mut negatives = vec![];
    let mut positives = vec![];
    let mut range = vec![];
    let mut items = 0;

    while if descending {a >= b} else {a <= b} {
        if to_regex {
            if a < 0.0 {
                negatives.push(a.abs());
            } else {
                positives.push(a.abs());
            }
        } else {
            range.push(pad(format_number(a), max_len));
        }

        a = if descending {a - step_value} else {a + step_value};
        items += 1;

        // Jump to the first item of the other sign, so that the output keeps
        // the same shape
        if items == MAX_RANGE_ITEMS {
            if descending && a >= 0.0 && b < 0.0 {
                a -= ((a / step_value).floor() + 1.0) * step_value;
            } else if !descending && a < 0.0 && b >= 0.0 {
                a += (-a / step_value).ceil() * step_value;
            } else {
                break;
            }
        } else if items > MAX_RANGE_ITEMS * 2 {
            break;
        }
    }

    if !to_regex {
        return Ok(Fill::Array(range));
    }

    let sort = |values: &mut Vec<f64>| values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    sort(&mut negatives);
    sort(&mut positives);

    let join = |values: &[f64]| values.iter()
        .map(|value| to_max_len(&format_number(*value), max_len))
        .collect::<Vec<_>>()
        .join("|");

    let positives = join(&positives);
    let negatives = match negatives.is_empty() {
        true => String::new(),
        false => format!("-(?:{})", join(&negatives)),
    };

    Ok(Fill::String(match (positives.is_empty(), negatives.is_empty()) {
        (false, false) => format!("{}|{}", positives, negatives),
        (false, true) => positives,
        (true, _) => negatives,
    }))
}

fn fill_letters(start: &str, end: &str, step: f64, to_regex: bool) -> Fill {
    if (!is_integer_string(start) && js_length(start) > 1) || (!is_integer_string(end) && js_length(end) > 1) {
        return Fill::Array(vec![]);
    }

    let first_unit = |text: &str| text.encode_utf16().next().unwrap() as f64;

    let mut a = first_unit(start);
    let b = first_unit(end);

    let descending = a > b;

    if to_regex && step == 1.0 {
        let (min, max) = (a.min(b), a.max(b));

        let start = from_char_code(min as u16);
        if min == max {
            return Fill::String(start.to_string());
        }

        let stop = from_char_code(max as u16);
        return Fill::String(format!("[{}-{}]", start, stop));
    }

    let mut range = vec![];

    while if descending {a >= b} else {a <= b} {
        range.push(from_char_code(a as u16).to_string());
        a = if descending {a - step} else {a + step};
    }

    match to_regex {
        true => Fill::String(range.join("|")),
        false => Fill::Array(range),
    }
}

/// The `is-number` package
fn is_number(value: &str) -> bool {
    !value.trim_matches(is_js_whitespace).is_empty() && js_number(value).is_finite()
}

/// `/^-?(0+)\d/`
fn has_padding(value: &str) -> bool {
    let value = value.strip_prefix('-').unwrap_or(value);
    value.starts_with('0') && value.chars().nth(1).is_some_and(|c| c.is_ascii_digit())
}

struct Token {
    pattern: String,
    count: Vec<Option<f64>>,
    string: String,
}

/// `toRegexRange(min, max, {wrap: false, strictZeros: true})`
fn to_regex_range(min: &str, max: &str) -> Result<String, Throw> {
    if !is_number(min) {
        return Err(Throw);
    }

    if min == max {
        return Ok(min.to_string());
    }

    if !is_number(max) {
        return Err(Throw);
    }

    let (min_value, max_value) = (js_number(min), js_number(max));
    let mut a = min_value.min(max_value);
    let b = min_value.max(max_value);

    if (a - b).abs() == 1.0 {
        return Ok(format!("{}|{}", min, max));
    }

    let padding = match has_padding(min) || has_padding(max) {
        true => Some(js_length(max)),
        false => None,
    };

    let mut negatives = vec![];
    let mut positives = vec![];

    if a < 0.0 {
        let new_min = if b < 0.0 {b.abs()} else {1.0};
        negatives = split_to_patterns(new_min, a.abs(), padding);
        a = 0.0;
    }

    if b >= 0.0 {
        positives = split_to_patterns(a, b, padding);
    }

    Ok(collate_patterns(&negatives, &positives))
}

fn collate_patterns(negatives: &[Token], positives: &[Token]) -> String {
    let contains = |tokens: &[Token], string: &str| tokens.iter().any(|token| token.string == string);

    let only_negative = negatives.iter()
        .filter(|token| !contains(positives, &token.string))
        .map(|token| format!("-{}", token.string));

    let intersected = negatives.iter()
        .filter(|token| contains(positives, &token.string))
        .map(|token| format!("-?{}", token.string));

    let only_positive = positives.iter()
        .filter(|token| !contains(negatives, &token.string))
        .map(|token| token.string.clone());

    only_negative.chain(intersected).chain(only_positive).collect::<Vec<_>>().join("|")
}

fn split_to_ranges(min: f64, max: f64) -> Vec<f64> {
    let count_nines = |value: f64, len: usize| {
        let text = format_number(value);
        let units: Vec<u16> = text.encode_utf16().collect();
        let prefix = String::from_utf16_lossy(&units[..units.len().saturating_sub(len)]);
        js_number(&format!("{}{}", prefix, "9".repeat(len)))
    };

    let count_zeros = |value: f64, zeros: i32| {
        value - (value % 10f64.powi(zeros))
    };

    let mut stops = vec![max];
    let add = |stops: &mut Vec<f64>, value: f64| {
        if !stops.contains(&value) {
            stops.push(value);
        }
    };

    let mut nines = 1;
    let mut stop = count_nines(min, nines);

    while min <= stop && stop <= max {
        add(&mut stops, stop);
        nines += 1;
        stop = count_nines(min, nines);
    }

    let mut zeros = 1;
    stop = count_zeros(max + 1.0, zeros) - 1.0;

    while min < stop && stop <= max {
        add(&mut stops, stop);
        zeros += 1;
        stop = count_zeros(max + 1.0, zeros) - 1.0;
    }

    stops.sort_by(|a, b| a.partial_cmp(b).unwrap());
    stops
}

fn range_to_pattern(start: &str, stop: &str) -> Token {
    if start == stop {
        return Token {pattern: start.to_string(), count: vec![], string: String::new()};
    }

    let start_units: Vec<u16> = start.encode_utf16().collect();
    let stop_units: Vec<u16> = stop.encode_utf16().collect();

    let mut pattern = String::new();
    let mut count = 0.0;

    for (index, start_digit) in start_units.iter().enumerate() {
        let start_digit = from_char_code(*start_digit);
        let stop_digit = stop_units.get(index).map(|unit| from_char_code(*unit));

        if Some(start_digit) == stop_digit {
            pattern.push(start_digit);
        } else if start_digit != '0' || stop_digit != Some('9') {
            pattern.push_str(&to_character_class(start_digit, stop_digit));
        } else {
            count += 1.0;
        }
    }

    if count > 0.0 {
        pattern.push_str("[0-9]");
    }

    Token {pattern, count: vec![Some(count)], string: String::new()}
}

fn to_character_class(a: char, b: Option<char>) -> String {
    let b_value = b.map(|b| js_number(&b.to_string())).unwrap_or(f64::NAN);
    let separator = if b_value - js_number(&a.to_string()) == 1.0 {""} else {"-"};

    let b = match b {
        Some(b) => b.to_string(),
        None => "undefined".to_string(),
    };

    format!("[{}{}{}]", a, separator, b)
}

fn to_quantifier(digits: &[Option<f64>]) -> String {
    let start = digits.first().copied().flatten().unwrap_or(0.0);
    let stop = digits.get(1).copied().flatten();

    // `stop` defaults to an empty string, which is falsy, as are 0 and NaN
    let stop = stop.filter(|stop| *stop != 0.0 && !stop.is_nan());

    if stop.is_none() && start <= 1.0 {
        return String::new();
    }

    match stop {
        Some(stop) => format!("{{{},{}}}", format_number(start), format_number(stop)),
        None => format!("{{{}}}", format_number(start)),
    }
}

fn pad_zeros(value: f64, max_len: usize) -> String {
    let diff = (max_len as i64 - js_length(&format_number(value)) as i64).unsigned_abs();

    match diff {
        0 => String::new(),
        1 => "0".to_string(),
        2 => "00".to_string(),
        _ => format!("0{{{}}}", diff),
    }
}

fn split_to_patterns(min: f64, max: f64, padding: Option<usize>) -> Vec<Token> {
    let ranges = split_to_ranges(min, max);

    let mut tokens: Vec<Token> = vec![];
    let mut start = min;
    let mut prev: Option<usize> = None;

    for max in ranges {
        let mut token = range_to_pattern(&format_number(start), &format_number(max));

        if padding.is_none()
            && let Some(prev) = prev
            && tokens[prev].pattern == token.pattern {
                let prev = &mut tokens[prev];

                if prev.count.len() > 1 {
                    prev.count.pop();
                }

                prev.count.push(token.count.first().copied().flatten());
                prev.string = format!("{}{}", prev.pattern, to_quantifier(&prev.count));

                start = max + 1.0;
                continue;
            }

        let zeros = match padding {
            Some(max_len) => pad_zeros(max, max_len),
            None => String::new(),
        };

        token.string = format!("{}{}{}", zeros, token.pattern, to_quantifier(&token.count));
        tokens.push(token);

        start = max + 1.0;
        prev = Some(tokens.len() - 1);
    }

    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compiled(input: &str) -> String {
        compile(input).unwrap()
    }

    #[test]
    fn compile_braces() {
        assert_eq!(compiled("a/{b,c}/d"), "a/(b|c)/d");
        assert_eq!(compiled("{a,{b,c}}"), "(a|(b|c))");
        assert_eq!(compiled("${a,b}"), "${a,b}");
        assert_eq!(compiled("${\\\\{*.js,*.ts}"), "${\\{*.js,*.ts}");
        assert_eq!(compiled("a`]b`*"), "a]b*");
        assert_eq!(compiled("{a"), "{a");
        assert_eq!(compiled("x]y"), "x\\]y");
    }

    #[test]
    fn compile_ranges() {
        assert_eq!(compiled("{1..3}"), "([1-3])");
        assert_eq!(compiled("{1..2}"), "(1|2)");
        assert_eq!(compiled("{a..c}"), "([a-c])");
        assert_eq!(compiled("{1..12}"), "([1-9]|1[0-2])");
        assert_eq!(compiled("{-2..2}"), "(-[12]|[0-2])");
        assert_eq!(compiled("{01..10}"), "(0[1-9]|10)");
        assert_eq!(compiled("{1..10..3}"), "(1|4|7|10)");
        assert_eq!(compiled("{a..e..2}"), "(a|c|e)");
        assert_eq!(compiled("{1..1000}"), "([1-9]|[1-9][0-9]{1,2}|1000)");
        assert_eq!(compiled("{a..bc}"), "{a..bc}");
        assert_eq!(compiled("{-10..-2..3}"), "(-(?:4|7|10))");
        assert_eq!(compiled("{a{b..c}d}"), "{a([b-c])d}");
        assert_eq!(compiled("{a..b{x}c{y}d}"), "{a..b{x}c{y}d}");
    }

    #[test]
    fn compile_errors() {
        assert!(compile("{\n..3}").is_err());
        assert!(compile(&"a".repeat(10001)).is_err());
    }
}
