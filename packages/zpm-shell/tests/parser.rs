use zpm_shell::ast::*;
use zpm_shell::{parse, parse_shell, stringify_shell_line};

fn parse_without_globs(source: &str) -> Result<ShellLine, zpm_shell::SyntaxError> {
    parse_shell(source, &|_| false)
}

const VALID_COMMANDS: &[&str] = &[
    "echo {",
    "echo {foo",
    "echo { foo",
    "echo {}",
    "echo foo{}bar",

    // It should allow shell lines to end with semicolons
    "echo foo;",

    // Redirections
    "echo foo >& 1",
    "echo foo >&1",
    "echo foo 2> bar",

    // Groups, parsable by bash
    "{ echo foo; }",
    "{ echo foo;}",

    // Groups, unparsable by bash, parsable by zsh
    "{ echo foo }",
    "{echo foo }",
    "{ echo foo}",
    "{echo foo}",

    // Background jobs; "&" should have the same precedence as ";"
    "echo foo &",
    "echo foo & echo bar",
    "echo foo & echo bar &",
    "echo foo && echo bar &",
    "echo foo; echo bar &",
    "sleep 3 && echo foo & echo bar",
    "echo foo | wc --chars &",
    "echo foo | wc --chars & echo bar",

    // Variables
    "echo ${FOO:=bar}",
    "echo ${FOO:=}",
    "echo ${FOO:- a b }",
    "echo ${FOO:+ a b }",
];

const INVALID_COMMANDS: &[&str] = &[
    // Empty shell lines; only fish supports these
    ";;",
    "echo foo;;",

    // Only zsh and fish support these
    "; ;",
    "echo foo; ;",

    "echo }",
    "echo foo}",

    // It shouldn't allow shell lines to start with semicolons
    "; echo foo",

    "& echo foo",
];

#[test]
fn valid_commands() {
    for command in VALID_COMMANDS {
        assert!(parse_without_globs(command).is_ok(), "should parse {:?}: {:?}", command, parse_without_globs(command));
    }
}

#[test]
fn invalid_commands() {
    for command in INVALID_COMMANDS {
        assert!(parse_without_globs(command).is_err(), "shouldn't parse {:?}", command);
    }
}

#[test]
fn syntax_error_message() {
    let error = parse_without_globs("echo foo;;").unwrap_err();

    assert_eq!(error.line, 1);
    assert_eq!(error.column, 10);
    assert!(error.message.starts_with("Expected "), "{}", error.message);
    assert!(error.message.ends_with("but \";\" found (line 1, column 10)."), "{}", error.message);
}

#[test]
fn syntax_error_expectations() {
    // Taken from the error messages of the original parser
    let tests = [
        ("$'", "Expected \"'\", \"\\\\\", \"\\\\U\", \"\\\\a\", \"\\\\b\", \"\\\\f\", \"\\\\n\", \"\\\\r\", \"\\\\t\", \"\\\\u\", \"\\\\v\", \"\\\\x\", or [^'] but end of input found (line 1, column 3)."),
        ("$'\\", "Expected \"'\", \"\\\\\", \"\\\\U\", \"\\\\a\", \"\\\\b\", \"\\\\f\", \"\\\\n\", \"\\\\r\", \"\\\\t\", \"\\\\u\", \"\\\\v\", \"\\\\x\", [0-7], [Ee], [\\\\'\"?], or [^'] but end of input found (line 1, column 4)."),
    ];

    for (source, message) in tests {
        assert_eq!(parse_without_globs(source).unwrap_err().message, message, "{:?}", source);
    }
}

fn command_args(line: &ShellLine) -> &Vec<Argument> {
    match &line[0].command.chain.command {
        Command::Command {args, ..} => args,
        command => panic!("unexpected command: {:?}", command),
    }
}

#[test]
fn redirection_fds() {
    // It shouldn't parse fds that aren't single digits as part of the redirection
    let line = parse_without_globs("echo 10> /dev/null").unwrap();
    let args = command_args(&line);

    assert_eq!(args.len(), 3);
    assert_eq!(args[1], Argument::Value(ValueArgument::text("10")));
    assert!(matches!(&args[2], Argument::Redirection(RedirectArgument {fd: None, ..})));

    // It shouldn't parse fds that aren't directly next to the redirection as part of the redirection
    let line = parse_without_globs("echo 1 > /dev/null").unwrap();
    let args = command_args(&line);

    assert_eq!(args.len(), 3);
    assert_eq!(args[1], Argument::Value(ValueArgument::text("1")));
    assert!(matches!(&args[2], Argument::Redirection(RedirectArgument {fd: None, ..})));

    let line = parse_without_globs("echo 2> /dev/null").unwrap();
    let args = command_args(&line);

    assert_eq!(args.len(), 2);
    assert!(matches!(&args[1], Argument::Redirection(RedirectArgument {fd: Some(2), subtype: RedirectType::Output, ..})));
}

#[test]
fn double_quoted_strings() {
    let tests = [
        ("\\\n", ""),
        ("\\\\", "\\"),
        ("\\\"", "\""),
        ("\\$", "$"),
        ("\\a", "\\a"),
    ];

    for (original, raw) in tests {
        let line = parse_without_globs(&format!("echo \"{}\"", original)).unwrap();
        assert_eq!(command_args(&line)[1], Argument::Value(ValueArgument::text(raw)), "{:?}", original);
    }
}

#[test]
fn ansi_c_strings() {
    let tests = [
        ("\\\\", "\\"),
        ("\\\"", "\""),
        ("\\'", "'"),
        ("\\e", "\x1b"),
        ("\\0", "\x00"),
        ("\\x7", "\x07"),
        ("\\x41", "A"),
        ("\\x4f", "O"),
        ("\\u0027", "'"),
        ("\\U0001F601", "😁"),
        ("\\z", "\\z"),

        // Like JavaScript strings, `\u` escapes are UTF-16 code units
        ("\\uD83D\\uDE00", "😀"),
        ("\\uD83D", "\u{FFFD}"),
    ];

    for (original, raw) in tests {
        let line = parse_without_globs(&format!("echo $'{}'", original)).unwrap();
        assert_eq!(command_args(&line)[1], Argument::Value(ValueArgument::text(raw)), "{:?}", original);
    }
}

#[test]
fn variable_values_keep_whitespace() {
    let line = parse_without_globs("echo ${A:+ b }").unwrap();

    let Argument::Value(value) = &command_args(&line)[1] else {
        panic!();
    };

    let ArgumentSegment::Variable(variable) = &value.segments[0] else {
        panic!();
    };

    assert_eq!(variable.alternative_value, Some(vec![
        ValueArgument::default(),
        ValueArgument::text("b"),
        ValueArgument::default(),
    ]));
}

#[test]
fn globs() {
    let line = parse("echo *.js foo").unwrap();
    let args = command_args(&line);

    assert_eq!(args[1], Argument::Value(ValueArgument {segments: vec![ArgumentSegment::Glob("*.js".to_string())]}));
    assert_eq!(args[2], Argument::Value(ValueArgument::text("foo")));
}

const STRINGIFIER_TESTS: &[(&str, &str)] = &[
    ("echo foo", "echo foo"),
    ("echo parapapa", "echo parapapa"),
    ("echo 'foo bar'", "echo 'foo bar'"),
    ("echo \"foo' bar'\"", "echo \"foo' bar'\""),
    ("echo foo; echo bar", "echo foo; echo bar"),
    ("echo foo; echo bar;", "echo foo; echo bar"),
    ("echo foo &", "echo foo &"),
    ("echo foo & echo bar", "echo foo & echo bar"),
    ("echo foo & echo bar &", "echo foo & echo bar &"),
    ("echo foo && echo bar || echo baz", "echo foo && echo bar || echo baz"),
    ("echo foo | wc --chars", "echo foo | wc --chars"),
    ("ls **/foo/*.txt", "ls **/foo/*.txt"),
    ("echo foo > bar", "echo foo > bar"),
    ("echo foo 2> bar", "echo foo 2> bar"),
    ("echo a$B\"c\"'d'", "echo a${B}cd"),
    ("echo $(echo a)", "echo $(echo a)"),
    ("echo ${A:+ b }c${D:- e}", "echo ${A:+ b }c${D:- e}"),
    ("echo ${A:=b}", "echo ${A:=b}"),
    ("echo $(( 1 + 2 * 3 - 4 / 5 ))", "echo $(( ( 1 + ( 2 * 3 ) ) - ( 4 / 5 ) ))"),
    ("echo $(( 7 - 2 - 3 * 5 / 6 ))", "echo $(( ( 7 - 2 ) - ( ( 3 * 5 ) / 6 ) ))"),
    ("(echo foo && echo bar)", "(echo foo && echo bar)"),
    ("{echo foo && echo bar}", "{ echo foo && echo bar; }"),
    ("FOO=bar echo foo", "FOO=bar echo foo"),
    ("FOO=bar BAZ=qux", "FOO=bar BAZ=qux"),
    ("FOO=$'\\x09'", "FOO=$'\\t'"),
    ("FOO=$'\\u0027'", "FOO=\"'\""),
    ("FOO=$'\\U0001F601'", "FOO=😁"),
    ("FOO=$'a\\tb\\tc'", "FOO=$'a\\tb\\tc'"),
    ("FOO=$'a\\\\b\\tc'", "FOO=$'a\\\\b\\tc'"),
];

#[test]
fn stringifier() {
    for (original, pretty_printed) in STRINGIFIER_TESTS {
        let line = parse(original).unwrap();
        assert_eq!(&stringify_shell_line(&line), pretty_printed, "{:?}", original);

        // The output must be parsed back into an equivalent AST
        assert_eq!(&stringify_shell_line(&parse(pretty_printed).unwrap()), pretty_printed, "{:?}", pretty_printed);
    }
}
