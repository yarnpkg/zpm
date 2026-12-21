//! A port of the Yarn Berry shell stringifier (`@yarnpkg/parsers/sources/shell.ts`).
//!
//! Differences from the original, all of them making sure that the output can
//! be parsed back into the same AST:
//!
//! - all the characters that need escaping are escaped, not only the first one;
//! - backslashes are escaped inside quoted strings;
//! - characters outside of the ASCII range are escaped using `\u` / `\U`;
//! - redirections keep their file descriptor (`2> file`).

use crate::ast::*;

pub fn stringify_shell_line(shell_line: &[ShellLineEntry]) -> String {
    stringify_shell_line_impl(shell_line, false)
}

fn stringify_shell_line_impl(shell_line: &[ShellLineEntry], end_semicolon: bool) -> String {
    shell_line.iter().enumerate()
        .map(|(index, entry)| {
            let suffix = match entry.kind {
                ShellLineType::Sequential if index != shell_line.len() - 1 || end_semicolon => ";",
                ShellLineType::Sequential => "",
                ShellLineType::Background => " &",
            };

            format!("{}{}", stringify_command_line(&entry.command), suffix)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn stringify_command_line(command_line: &CommandLine) -> String {
    let mut result = stringify_command_chain(&command_line.chain);

    if let Some(then) = &command_line.then {
        let operator = match then.kind {
            CommandLineType::And => "&&",
            CommandLineType::Or => "||",
        };

        result.push_str(&format!(" {} {}", operator, stringify_command_line(&then.line)));
    }

    result
}

pub fn stringify_command_chain(command_chain: &CommandChain) -> String {
    let mut result = stringify_command(&command_chain.command);

    if let Some(then) = &command_chain.then {
        let operator = match then.kind {
            PipeType::Stdout => "|",
            PipeType::StdoutAndStderr => "|&",
        };

        result.push_str(&format!(" {} {}", operator, stringify_command_chain(&then.chain)));
    }

    result
}

pub fn stringify_command(command: &Command) -> String {
    let stringify_redirects = |args: &[RedirectArgument]| {
        args.iter()
            .map(|arg| format!(" {}", stringify_redirect_argument(arg)))
            .collect::<String>()
    };

    match command {
        Command::Command {args, envs} => {
            let mut parts = envs.iter()
                .map(stringify_env_segment)
                .collect::<Vec<_>>();

            parts.extend(args.iter().map(stringify_argument));
            parts.join(" ")
        },

        Command::Subshell {subshell, args} => {
            format!("({}){}", stringify_shell_line(subshell), stringify_redirects(args))
        },

        Command::Group {group, args} => {
            // Bash compat
            format!("{{ {} }}{}", stringify_shell_line_impl(group, true), stringify_redirects(args))
        },

        Command::Envs {envs} => {
            envs.iter()
                .map(stringify_env_segment)
                .collect::<Vec<_>>()
                .join(" ")
        },
    }
}

pub fn stringify_env_segment(env_segment: &EnvSegment) -> String {
    format!("{}={}", env_segment.name, env_segment.args.first().map(stringify_value_argument).unwrap_or_default())
}

pub fn stringify_argument(argument: &Argument) -> String {
    match argument {
        Argument::Redirection(redirection) => stringify_redirect_argument(redirection),
        Argument::Value(value) => stringify_value_argument(value),
    }
}

pub fn stringify_redirect_argument(argument: &RedirectArgument) -> String {
    let fd = argument.fd
        .map(|fd| fd.to_string())
        .unwrap_or_default();

    let args = argument.args.iter()
        .map(stringify_value_argument)
        .collect::<Vec<_>>()
        .join(" ");

    format!("{}{} {}", fd, argument.subtype.as_str(), args)
}

pub fn stringify_value_argument(argument: &ValueArgument) -> String {
    argument.segments.iter()
        .map(stringify_argument_segment)
        .collect()
}

/// Approximates the `\p{C}` Unicode category (control, format, surrogate,
/// private use, and unassigned characters) for the characters we're likely
/// to encounter.
fn is_other_char(c: char) -> bool {
    if c.is_control() {
        return true;
    }

    matches!(c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x180E |
        0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB |
        0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F |
        0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD
    )
}

fn get_escaped_control_char(c: char) -> String {
    match c {
        '\x0c' => "\\f".to_string(),
        '\n' => "\\n".to_string(),
        '\r' => "\\r".to_string(),
        '\t' => "\\t".to_string(),
        '\x0b' => "\\v".to_string(),
        '\0' => "\\0".to_string(),
        c if (c as u32) < 0x80 => format!("\\x{:02x}", c as u32),
        c if (c as u32) <= 0xffff => format!("\\u{:04x}", c as u32),
        c => format!("\\U{:08x}", c as u32),
    }
}

fn quote_if_needed(text: &str) -> String {
    if text.is_empty() {
        return "''".to_string();
    }

    let needs_quotes = text.chars()
        .any(|c| matches!(c, '(' | ')' | '}' | '<' | '>' | '$' | '|' | '&' | ';' | '"' | '\'' | '\n' | '\t' | ' ' | '\\'));

    if !needs_quotes {
        return text.to_string();
    }

    let has_single_quote = text.contains('\'');
    let has_control_chars = text.chars().any(|c| c == '\t' || is_other_char(c));

    if !has_single_quote && !has_control_chars {
        return format!("'{}'", text);
    }

    if !has_single_quote {
        let mut result = String::from("$'");

        for c in text.chars() {
            if c == '\t' || is_other_char(c) {
                result.push_str(&get_escaped_control_char(c));
            } else if c == '\\' {
                result.push_str("\\\\");
            } else {
                result.push(c);
            }
        }

        result.push('\'');
        return result;
    }

    let mut result = String::from("\"");

    for c in text.chars() {
        match c {
            '\\' => result.push_str("\\\\"),
            '$' => result.push_str("\\$"),
            '"' => result.push_str("\\\""),
            c if c == '\t' || is_other_char(c) => result.push_str(&format!("\"$'{}'\"", get_escaped_control_char(c))),
            c => result.push(c),
        }
    }

    result.push('"');
    result
}

pub fn stringify_argument_segment(argument_segment: &ArgumentSegment) -> String {
    let double_quote_if_requested = |string: String, quote: bool| {
        if quote {
            format!("\"{}\"", string)
        } else {
            string
        }
    };

    match argument_segment {
        ArgumentSegment::Text(text) => {
            quote_if_needed(text)
        },

        ArgumentSegment::Glob(pattern) => {
            pattern.clone()
        },

        ArgumentSegment::Shell {shell, quoted} => {
            double_quote_if_requested(format!("$({})", stringify_shell_line(shell)), *quoted)
        },

        ArgumentSegment::Variable(variable) => {
            double_quote_if_requested(stringify_variable(variable), variable.quoted)
        },

        ArgumentSegment::Arithmetic {arithmetic, ..} => {
            format!("$(( {} ))", stringify_arithmetic_expression(arithmetic))
        },
    }
}

fn stringify_variable(variable: &VariableSegment) -> String {
    let stringify_values = |values: &[ValueArgument]| {
        values.iter()
            .map(stringify_value_argument)
            .collect::<Vec<_>>()
            .join(" ")
    };

    if let Some(default_value) = &variable.default_value {
        let operator = if variable.assign {":="} else {":-"};
        return format!("${{{}{}{}}}", variable.name, operator, stringify_values(default_value));
    }

    if let Some(alternative_value) = &variable.alternative_value {
        return format!("${{{}:+{}}}", variable.name, stringify_values(alternative_value));
    }

    format!("${{{}}}", variable.name)
}

pub fn stringify_arithmetic_expression(expression: &ArithmeticExpression) -> String {
    let stringify_and_parenthesize_if_needed = |expression: &ArithmeticExpression| {
        // Right now we parenthesize all arithmetic operator expressions because it's easier
        match expression {
            ArithmeticExpression::Operation {..} => format!("( {} )", stringify_arithmetic_expression(expression)),
            _ => stringify_arithmetic_expression(expression),
        }
    };

    match expression {
        ArithmeticExpression::Number(value) => {
            format_number(*value)
        },

        ArithmeticExpression::Variable(variable) => {
            variable.name.clone()
        },

        ArithmeticExpression::Operation {operator, left, right} => {
            format!("{} {} {}", stringify_and_parenthesize_if_needed(left), operator.as_str(), stringify_and_parenthesize_if_needed(right))
        },
    }
}

/// Formats a number the same way JavaScript's `String(number)` would
/// (`Number::toString` in the specification).
pub fn format_number(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }

    if value.is_infinite() {
        return if value > 0.0 {"Infinity".to_string()} else {"-Infinity".to_string()};
    }

    if value == 0.0 {
        return "0".to_string();
    }

    // Rust gives us the shortest digits that round-trip, which is what
    // JavaScript uses as well; we just need to lay them out the same way
    let scientific
        = format!("{:e}", value.abs());
    let (mantissa, exponent)
        = scientific.split_once('e').unwrap();

    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exponent.parse::<i32>().unwrap() + 1;

    let body = if k <= n && n <= 21 {
        format!("{}{}", digits, "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{}", "0".repeat(-n as usize), digits)
    } else {
        let exponent = match n - 1 {
            e if e >= 0 => format!("+{}", e),
            e => e.to_string(),
        };

        match k {
            1 => format!("{}e{}", digits, exponent),
            _ => format!("{}.{}e{}", &digits[..1], &digits[1..], exponent),
        }
    };

    match value < 0.0 {
        true => format!("-{}", body),
        false => body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_formatting() {
        // Taken from `String(value)` in Node.js
        let tests = [
            (0.0, "0"),
            (-0.0, "0"),
            (100.0, "100"),
            (-44.0, "-44"),
            (123.456, "123.456"),
            (1.0 / 3.0, "0.3333333333333333"),
            (0.000001, "0.000001"),
            (1e-7, "1e-7"),
            (-1.5e-10, "-1.5e-10"),
            (123e-20, "1.23e-18"),
            (1e20, "100000000000000000000"),
            (1e21, "1e+21"),
            (9.99999999998e23, "9.99999999998e+23"),
            (9007199254740992.0, "9007199254740992"),
            (f64::MAX, "1.7976931348623157e+308"),
            (5e-324, "5e-324"),
            (f64::NAN, "NaN"),
            (f64::NEG_INFINITY, "-Infinity"),
        ];

        for (value, expected) in tests {
            assert_eq!(format_number(value), expected, "{:?}", value);
        }
    }
}
