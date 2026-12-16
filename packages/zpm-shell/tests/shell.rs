//! A port of the test suite of the Yarn Berry shell
//! (`packages/yarnpkg-shell/tests/shell.test.ts`), including the tests of
//! the pull requests ported along with the shell.

mod common;

use std::time::{Duration, Instant};

use common::{TempDir, js, sh, strip_ansi};
use zpm_shell::ShellError;

mod simple {
    use super::*;

    #[test]
    fn empty_commands() {
        for command in ["", "  ", "  \t   \t   \t  "] {
            sh(command).expect(0, "", "");
            sh(command).args(&["hello", "world"]).expect(0, "", "");
        }
    }

    #[test]
    fn colon_builtin() {
        sh(":").expect(0, "", "");
    }

    #[test]
    fn regular_command() {
        sh("echo hello").expect_stdout("hello\n");
    }

    #[test]
    fn empty_string_argument() {
        sh(r#"node -pe "process.argv[2]" "" 1"#).expect_stdout("1\n");
        sh(r#"echo-arguments "" ''"#).expect_stdout("\"\"\n\"\"\n");
    }

    #[test]
    fn command_not_found() {
        sh("this-command-doesnt-exist-sorry").expect(127, "", "command not found: this-command-doesnt-exist-sorry\n");
    }

    #[test]
    fn exit_code() {
        sh("exit 1").expect(1, "", "");
        sh("exit 42").expect(42, "", "");
        sh("false; exit").expect(1, "", "");
    }

    #[test]
    fn lists() {
        sh("true || echo failed").expect(0, "", "");
        sh("false && echo failed").expect(1, "", "");
        sh("false || echo succeeds").expect_stdout("succeeds\n");
        sh("true && echo succeeds").expect_stdout("succeeds\n");
        sh("echo foo; echo bar").expect_stdout("foo\nbar\n");
    }

    #[test]
    fn exit_stops_the_execution() {
        sh("echo hello; exit 1; echo world").expect(1, "hello\n", "");
        sh("echo hello && exit 0 && echo world").expect(0, "hello\n", "");
        sh("{ exit 3; }; echo world").expect(3, "", "");
        sh("(exit 3); echo world").expect(0, "world\n", "");
    }

    #[test]
    fn subshells() {
        sh("true || (echo hello; echo world)").expect(0, "", "");
        sh("false || (echo hello; echo world)").expect_stdout("hello\nworld\n");
        sh("false && (echo hello; echo world)").expect(1, "", "");
        sh("true && (echo hello; echo world)").expect_stdout("hello\nworld\n");
        sh("false; (echo $?)").expect_stdout("1\n");
    }

    #[test]
    fn groups() {
        sh("true || {echo hello; echo world}").expect(0, "", "");
        sh("false || {echo hello; echo world}").expect_stdout("hello\nworld\n");
        sh("false && {echo hello; echo world}").expect(1, "", "");
        sh("true && {echo hello; echo world}").expect_stdout("hello\nworld\n");
        sh("false; {echo $?}").expect_stdout("1\n");
    }

    #[test]
    fn substitutions() {
        sh("echo $(echo foo)bar").expect_stdout("foobar\n");
        sh("echo $(echo 'foo      bar')bar").expect_stdout("foo barbar\n");
        sh("echo-arguments \"$(echo 'foo      bar')\"").expect_stdout("\"foo      bar\"\n");
        sh("echo-arguments $(true)").expect_stdout("");
        sh("echo-arguments \"$(true)\"").expect_stdout("\"\"\n");
        sh("echo-arguments a$(echo ' b ')c").expect_stdout("\"a\"\n\"b\"\n\"c\"\n");
    }

    #[test]
    fn subshell_redirections() {
        let tmp = TempDir::new();

        sh(format!("(echo \"hello world\") > \"{}\"", tmp.arg("file"))).expect_stdout("");
        assert_eq!(tmp.read("file"), "hello world\n");

        sh(format!("(echo \"hello world\"; echo \"goodbye world\") > \"{}\"", tmp.arg("file"))).expect_stdout("");
        assert_eq!(tmp.read("file"), "hello world\ngoodbye world\n");
    }

    #[test]
    fn group_redirections() {
        let tmp = TempDir::new();

        sh(format!("{{echo \"hello world\"}} > \"{}\"", tmp.arg("file"))).expect_stdout("");
        assert_eq!(tmp.read("file"), "hello world\n");

        sh(format!("{{echo \"hello world\"; echo \"goodbye world\"}} > \"{}\"", tmp.arg("file"))).expect_stdout("");
        assert_eq!(tmp.read("file"), "hello world\ngoodbye world\n");
    }

    #[cfg(unix)]
    #[test]
    fn subshells_read_inherited_stdin() {
        sh("( cat )").stdin("hello world").expect_stdout("hello world");

        let tmp = TempDir::new();
        tmp.write("file", "hello world\n");

        sh(format!("( cat ) < \"{}\"", tmp.arg("file"))).expect_stdout("hello world\n");
    }

    #[cfg(unix)]
    #[test]
    fn groups_read_inherited_stdin() {
        sh("{ cat; }").stdin("hello world").expect_stdout("hello world");

        let tmp = TempDir::new();
        tmp.write("file", "hello world\n");

        sh(format!("{{ cat; }} < \"{}\"", tmp.arg("file"))).expect_stdout("hello world\n");
    }

    #[test]
    fn subshells_dont_mutate_the_parent_state() {
        sh("(FOO=hello); echo $FOO").expect(1, "", "Unbound variable \"FOO\"\n");
    }

    #[test]
    fn groups_mutate_the_current_state() {
        sh("{FOO=hello}; echo $FOO").expect_stdout("hello\n");
    }

    #[test]
    fn many_processes() {
        let command = vec![js(""); 12].join("; ");
        sh(command).expect_stdout("");
    }

    #[test]
    fn non_existent_cwd() {
        let tmp = TempDir::new();
        let cwd = tmp.join("doesnt-exist");

        match sh("").cwd(&cwd).run() {
            Err(ShellError::Fatal(message)) => assert_eq!(message, format!("Cannot execute command in non-existent directory: \"{}\"", cwd.display())),
            other => panic!("Unexpected result: {:?}", other),
        }
    }

    #[test]
    fn syntax_errors() {
        assert!(matches!(sh("echo foo;;").run(), Err(ShellError::Syntax(_))));
    }
}

mod variables {
    use super::*;

    #[test]
    fn exit_code_variable() {
        sh("true; echo $?").expect_stdout("0\n");
        sh("false; echo $?").expect_stdout("1\n");
        sh("echo $?").expect_stdout("0\n");
        sh("false || echo $?").expect_stdout("1\n");
    }

    #[test]
    fn argument_count() {
        sh("echo $#").expect_stdout("0\n");
        sh("echo $#").args(&["hello", "world"]).expect_stdout("2\n");
    }

    #[test]
    fn individual_arguments() {
        sh("echo $0").args(&["hello", "world"]).expect_stdout("hello\n");
        sh("echo $1").args(&["hello", "world"]).expect_stdout("world\n");
    }

    #[test]
    fn argument_spread() {
        sh("node -p 'JSON.stringify(process.argv.slice(1))' \"$@\"").args(&["hello", "world"]).expect_stdout("[\"hello\",\"world\"]\n");
        sh("echo-arguments \"$@\"").args(&["hello world", ""]).expect_stdout("\"hello world\"\n\"\"\n");
        sh("echo-arguments \"$@\"").expect_stdout("");
        sh("echo-arguments \"x${@}y\"").args(&["a", "b"]).expect_stdout("\"xa\"\n\"by\"\n");
        sh("echo-arguments $@").args(&["hello world", "foo"]).expect_stdout("\"hello\"\n\"world\"\n\"foo\"\n");
        sh("echo-arguments x${@}y").args(&["a", "b"]).expect_stdout("\"xa\"\n\"by\"\n");
        sh("echo-arguments \"$*\"").args(&["hello", "world"]).expect_stdout("\"hello world\"\n");
        sh("echo-arguments $*").args(&["hello", "world"]).expect_stdout("\"hello\"\n\"world\"\n");
    }

    #[test]
    fn arguments_injection() {
        sh("echo-arguments").args(&["hello world", "foo"]).expect_stdout("\"hello world\"\n\"foo\"\n");
        sh("echo hello && echo-arguments").args(&["foo"]).expect_stdout("hello\n\"foo\"\n");
        sh("echo hello | echo-arguments").args(&["foo"]).expect_stdout("\"foo\"\n");
        sh("echo-arguments $0").args(&["foo", "bar"]).expect_stdout("\"foo\"\n");
        sh("{ echo-arguments $0; }").args(&["foo", "bar"]).expect_stdout("\"foo\"\n");
        sh("FOO=$0; echo-arguments $FOO").args(&["foo", "bar"]).expect_stdout("\"foo\"\n");
        sh("echo-arguments ${FOO:-$1}").args(&["foo", "bar"]).expect_stdout("\"bar\"\n");
        sh("echo-arguments $(( $0 + 1 ))").args(&["1"]).expect_stdout("\"2\"\n");
    }

    #[test]
    fn pid() {
        sh("echo $$").expect_stdout(&format!("{}\n", std::process::id()));
    }

    #[cfg(unix)]
    #[test]
    fn ppid() {
        let ppid = unsafe { libc_getppid() };
        sh("echo $PPID").expect_stdout(&format!("{}\n", ppid));
    }

    #[cfg(unix)]
    unsafe extern "C" {
        #[link_name = "getppid"]
        fn libc_getppid() -> i32;
    }

    #[test]
    fn random() {
        let numbers = |command: &str| -> Vec<u32> {
            let output = sh(command).output();
            assert_eq!(output.exit_code, 0, "{}", output.stderr);

            output.stdout.trim().split('/').map(|number| number.trim().parse::<u32>().unwrap()).collect()
        };

        let values = numbers("echo $RANDOM");
        assert_eq!(values.len(), 1);
        assert!(values[0] < 32768);

        let values = numbers("echo $RANDOM / $RANDOM / $RANDOM");
        assert_eq!(values.len(), 3);
        assert!(values.iter().all(|value| *value < 32768));
        assert!(!(values[0] == values[1] && values[1] == values[2]));

        let values = numbers("RANDOM=foo ; echo $RANDOM");
        assert_eq!(values.len(), 1);
        assert!(values[0] < 32768);
    }

    #[test]
    fn splitting() {
        sh("FOO=\"hello world\"; echo-arguments $FOO").expect_stdout("\"hello\"\n\"world\"\n");
        sh("FOO=\"\"; echo-arguments $FOO").expect_stdout("");
        sh("FOO=\"hello   world\"; echo-arguments \"$FOO\"").expect_stdout("\"hello   world\"\n");
        sh("FOO=\"hello   world\"; echo-arguments '$FOO'").expect_stdout("\"$FOO\"\n");
        sh("FOO=\"\"; echo-arguments \"$FOO\"").expect_stdout("\"\"\n");
    }

    #[test]
    fn assignment_prefix() {
        sh(js("process.stdout.write(process.env.PORT)").replace("node", "PORT=1234 node")).expect_stdout("1234");
        sh(format!("HOST=\"localhost\" PORT=1234 {}", js("process.stdout.write(process.env.HOST + \":\" + process.env.PORT)"))).expect_stdout("localhost:1234");
        sh(format!("HOST=\"local\"$(echo $0) PORT=1234 {}", js("process.stdout.write(process.env.HOST + \":\" + process.env.PORT)"))).args(&["host"]).expect_stdout("localhost:1234");
        sh(format!("HOST=\"localhost\" PORT=1234 HOST= {}", js("process.stdout.write(process.env.HOST + \":\" + process.env.PORT)"))).expect_stdout(":1234");
    }

    #[test]
    fn assignment_prefix_doesnt_persist() {
        sh("FOO=1 ; FOO=2 echo hello ; echo $FOO").expect_stdout("hello\n1\n");
        sh(format!("FOO=1 ; FOO=2 echo hello ; {}", js("process.stdout.write(process.env.FOO)"))).expect_stdout("hello\n1");
        sh("FOO=2 echo hello ; echo $FOO").expect(1, "hello\n", "Unbound variable \"FOO\"\n");
    }

    #[test]
    fn assignment_without_command() {
        sh(format!("FOO=1 ; FOO=2 ; {}", js("process.stdout.write(process.env.FOO)"))).expect_stdout("2");
        sh("FOO=1 BAR=2 ; echo hello ; echo $BAR").expect_stdout("hello\n2\n");
        sh("FOO=1 ; FOO=2 echo $FOO").expect_stdout("1\n");
    }

    #[test]
    fn assignment_with_redirection() {
        let tmp = TempDir::new();

        sh(format!("FOO=1 ; FOO=2 > \"{}\" ; echo $FOO", tmp.arg("file"))).expect_stdout("2\n");
        assert_eq!(tmp.read("file"), "");

        sh(format!("FOO=1 ; FOO=2 > \"{}\" ; echo $FOO", tmp.arg("--"))).expect_stdout("2\n");
        assert_eq!(tmp.read("--"), "");
    }

    #[test]
    fn assignment_with_input_redirection_doesnt_copy() {
        let tmp = TempDir::new();
        tmp.write("source", "hello world\n");

        sh(format!("FOO=1 ; FOO=2 < \"{source}\" ; FOO=3 < \"{source}\" > \"{target}\" ; echo $FOO", source = tmp.arg("source"), target = tmp.arg("target"))).expect_stdout("3\n");
        assert_eq!(tmp.read("target"), "");
    }

    #[test]
    fn assignment_with_stdin_fd_redirection() {
        sh("FOO=1 ; FOO=2 <&0 ; echo $FOO").stdin("hello world\n").expect_stdout("2\n");
    }

    #[cfg(unix)]
    #[test]
    fn assignment_with_endless_input_redirection() {
        let start = Instant::now();
        sh("FOO=1 ; FOO=2 < /dev/zero ; echo $FOO").expect_stdout("2\n");
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn assignment_with_failing_redirection() {
        let tmp = TempDir::new();

        sh(format!("FOO=1 ; FOO=2 < \"{}\" ; echo $FOO", tmp.arg("missing"))).expect_fatal("ENOENT: no such file or directory, open");
        sh("FOO=1 ; FOO=2 >&42 ; echo $FOO").expect(0, "1\n", "Bad file descriptor: \"42\"\n");
    }

    #[test]
    fn environment_variables() {
        sh("echo $FOOBAR").env(&[("FOOBAR", "hello world")]).expect_stdout("hello world\n");
    }

    #[test]
    fn default_values() {
        sh("echo \"${DOESNT_EXIST:-hello world}\"").expect_stdout("hello world\n");
        sh("echo \"${1:-hello world}\"").expect_stdout("hello world\n");
        sh("echo \"foo${DOESNT_EXIST:-}bar\"").expect_stdout("foobar\n");
        sh("echo \"${FOOBAR:-hello world}\"").env(&[("FOOBAR", "")]).expect_stdout("hello world\n");
    }

    #[test]
    fn alternative_values() {
        sh("echo \"${FOOBAR:+hello world}\"").env(&[("FOOBAR", "goodbye world")]).expect_stdout("hello world\n");
        sh("echo \"${FOOBAR:+hello world}\"").expect_stdout("\n");
        sh("echo \"foo${FOOBAR:+hello world}bar\"").env(&[("FOOBAR", "")]).expect_stdout("foobar\n");
        sh("echo \"${0:+hello world}\"").args(&["goodbye world"]).expect_stdout("hello world\n");
        sh("echo \"${0:+hello world}\"").expect_stdout("\n");
        sh("echo \"${0:+hello world}\"").args(&[""]).expect_stdout("\n");
        sh("echo \"foo${FOOBAR:+}bar\"").env(&[("FOOBAR", "goodbye world")]).expect_stdout("foobar\n");
    }

    #[test]
    fn assigned_default_values() {
        sh("echo \"${DOESNT_EXIST:=hello world}\" \"$DOESNT_EXIST\"").expect_stdout("hello world hello world\n");
        sh("echo ${FOOBAR:=hello}; echo $FOOBAR").expect_stdout("hello\nhello\n");
        sh("echo ${FOOBAR:=hello} && echo $FOOBAR").expect_stdout("hello\nhello\n");
        sh("echo \"${FOOBAR:=hello}\" \"$FOOBAR\"").env(&[("FOOBAR", "goodbye")]).expect_stdout("goodbye goodbye\n");
        sh("FOOBAR=; echo \"${FOOBAR:=hello}\" \"$FOOBAR\"").expect_stdout("hello hello\n");
        sh("echo \"foo${DOESNT_EXIST:=}bar\"; echo \"[$DOESNT_EXIST]\"").expect_stdout("foobar\n[]\n");
        sh("(echo ${FOOBAR:=hello}); echo \"${FOOBAR:-unset}\"").expect_stdout("hello\nunset\n");
        sh("echo ${0:=hello}").expect(1, "", "Cannot assign to argument #0\n");
    }

    #[cfg(unix)]
    #[test]
    fn assigned_default_values_in_pipelines() {
        sh("echo ${FOOBAR:=hello} | cat; echo \"${FOOBAR:-unset}\"").expect_stdout("hello\nunset\n");
    }

    #[test]
    fn whitespace_around_default_values() {
        sh("FOO=hi && echo ${FOO:+hello }world").expect_stdout("hello world\n");
        sh("FOO=hi && echo hello${FOO:+ world}").expect_stdout("hello world\n");
        sh("FOO=hi && echo \"[${FOO:+ hello }]\"").expect_stdout("[ hello ]\n");
        sh("echo ${DOESNT_EXIST:-hello }world").expect_stdout("hello world\n");
        sh("echo \"[${DOESNT_EXIST:- hello }]\"").expect_stdout("[ hello ]\n");
    }

    #[test]
    fn whitespace_around_unquoted_variables() {
        sh("echo a${FOO}b").env(&[("FOO", " hello ")]).expect_stdout("a hello b\n");
        sh("echo a${FOO}b").env(&[("FOO", " ")]).expect_stdout("a b\n");
        sh("echo-arguments a${FOO}b").env(&[("FOO", "")]).expect_stdout("\"ab\"\n");
    }

    #[test]
    fn unbound_variables() {
        sh("echo $INEXISTENT && echo OK || echo KO").expect(0, "KO\n", "Unbound variable \"INEXISTENT\"\n");
        sh("echo $42 && echo OK || echo KO").expect(0, "KO\n", "Unbound argument #42\n");
    }

    #[test]
    fn pwd() {
        let tmp = TempDir::new();
        let cwd = std::env::current_dir().unwrap();

        sh(format!("cd \"{}\"; echo $PWD", tmp.arg(""))).expect_stdout(&format!("{}\n", tmp.path().display()));
        sh(format!("cd \"{}\"; echo $OLDPWD", tmp.arg(""))).expect_stdout(&format!("{}\n", cwd.display()));
        sh("echo $PWD").cwd(tmp.path()).expect_stdout(&format!("{}\n", tmp.path().display()));
        sh("echo \"[$OLDPWD]\"").expect_stdout("[]\n");
    }

    #[test]
    fn pwd_of_processes() {
        let tmp = TempDir::new();
        tmp.mkdir("sub");

        sh(format!("cd sub && {}", js("process.stdout.write(process.env.PWD)"))).cwd(tmp.path()).expect_stdout(&tmp.join("sub").display().to_string());
    }
}

mod redirections {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn input_file() {
        let tmp = TempDir::new();
        tmp.write("file", "hello world\n");

        sh(format!("cat < \"{}\"", tmp.arg("file"))).expect_stdout("hello world\n");
        sh(format!("cat 0< \"{}\"", tmp.arg("file"))).expect_stdout("hello world\n");
    }

    #[test]
    fn input_file_into_builtin() {
        let tmp = TempDir::new();
        tmp.write("file", "hello world\n");

        sh(format!("echo-stdin < \"{}\"", tmp.arg("file"))).expect_stdout("hello world\n");
    }

    #[test]
    fn multiple_inputs() {
        let tmp = TempDir::new();
        tmp.write("file1", "foo bar baz\n");
        tmp.write("file2", "hello world\n");

        sh(format!("{} < \"{}\" < \"{}\"", js("process.stdin.pipe(process.stdout)"), tmp.arg("file1"), tmp.arg("file2"))).expect_stdout("foo bar baz\nhello world\n");
    }

    #[test]
    fn input_unsupported_fd() {
        let tmp = TempDir::new();
        tmp.write("file", "hello world\n");

        for fd in [1, 2, 3] {
            sh(format!("echo-stdin {}< \"{}\"", fd, tmp.arg("file"))).expect_fatal(&format!("Unsupported file descriptor: \"{}\"", fd));
            sh(format!("echo-stdin {}<<< \"hello world\"", fd)).expect_fatal(&format!("Unsupported file descriptor: \"{}\"", fd));
        }
    }

    #[test]
    fn here_strings() {
        sh("echo-stdin <<< \"hello world\"").expect_stdout("hello world\n");
        sh("echo-stdin 0<<< \"hello world\"").expect_stdout("hello world\n");
        sh(format!("{} <<< \"hello world\"", js("process.stdin.pipe(process.stdout)"))).expect_stdout("hello world\n");
    }

    #[test]
    fn redirection_only_input() {
        let tmp = TempDir::new();
        tmp.write("file", "hello world\n");

        sh(format!("< \"{}\"", tmp.arg("file"))).expect_stdout("hello world\n");
        sh(format!("echo \"$(< \"{}\")\"", tmp.arg("file"))).expect_stdout("hello world\n");
    }

    #[test]
    fn redirection_only_stdin_fd() {
        sh("<&0").stdin("hello world\n").expect_stdout("hello world\n");
        sh("0<&0").stdin("hello world\n").expect_stdout("hello world\n");
    }

    #[test]
    fn input_from_output_fds() {
        for (command, fd) in [("echo-stdin <&1", 1), ("echo-stdin <&2", 2), ("<&1", 1), ("<&2", 2)] {
            sh(command).expect(1, "", &format!("Bad file descriptor: \"{}\"\n", fd));
        }
    }

    #[test]
    fn large_redirection_only_copies() {
        let tmp = TempDir::new();
        let content = vec![b'x'; 4 * 1024 * 1024];
        tmp.write("source", &content);

        sh(format!("< \"{}\" > \"{}\"", tmp.arg("source"), tmp.arg("target"))).expect_stdout("");
        assert!(common::read_bytes(&tmp.join("target")) == content);
    }

    #[test]
    fn redirection_only_errors() {
        let tmp = TempDir::new();
        tmp.write("source", "hello world\n");

        sh(format!("< \"{}\" > \"{}\"", tmp.arg("source"), tmp.arg("missing/target"))).expect_fatal("ENOENT: no such file or directory, open");
        sh(format!("< \"{}\"", tmp.arg("missing"))).expect_fatal("ENOENT: no such file or directory, open");
        sh(format!("echo \"$(< \"{}\")\"", tmp.arg("missing"))).expect_fatal("ENOENT: no such file or directory, open");
    }

    #[test]
    fn output() {
        let tmp = TempDir::new();

        sh(format!("echo \"hello world\" > \"{}\"", tmp.arg("file"))).expect_stdout("");
        assert_eq!(tmp.read("file"), "hello world\n");

        sh(format!("echo \"hello world\" > \"{}\"; echo foo", tmp.arg("file"))).expect_stdout("foo\n");
        assert_eq!(tmp.read("file"), "hello world\n");

        sh(format!("echo \"hello world\" > \"{}\" && echo foo", tmp.arg("file"))).expect_stdout("foo\n");
        assert_eq!(tmp.read("file"), "hello world\n");
    }

    #[test]
    fn piped_builtin_redirections() {
        let tmp = TempDir::new();

        sh(format!("echo \"hello world\" > \"{}\" | echo \"foo bar\" > \"{}\"; echo test", tmp.arg("file1"), tmp.arg("file2"))).expect_stdout("test\n");
        assert_eq!(tmp.read("file1"), "hello world\n");
        assert_eq!(tmp.read("file2"), "foo bar\n");
    }

    #[test]
    fn output_fds() {
        let tmp = TempDir::new();
        let program = js("console.log(`foo`), console.error(`bar`)");

        sh(format!("{} 1> \"{}\"", program, tmp.arg("file"))).expect(0, "", "bar\n");
        assert_eq!(tmp.read("file"), "foo\n");

        sh(format!("{} 2> \"{}\"", program, tmp.arg("file"))).expect(0, "foo\n", "");
        assert_eq!(tmp.read("file"), "bar\n");

        tmp.write("file", "foo bar baz\n");
        sh(format!("{} 1>> \"{}\"", program, tmp.arg("file"))).expect(0, "", "bar\n");
        assert_eq!(tmp.read("file"), "foo bar baz\nfoo\n");

        tmp.write("file", "foo bar baz\n");
        sh(format!("{} 2>> \"{}\"", program, tmp.arg("file"))).expect(0, "foo\n", "");
        assert_eq!(tmp.read("file"), "foo bar baz\nbar\n");
    }

    #[test]
    fn multiple_outputs() {
        let tmp = TempDir::new();

        sh(format!("echo \"hello world\" > \"{}\" > \"{}\"", tmp.arg("file1"), tmp.arg("file2"))).expect_stdout("");
        assert_eq!(tmp.read("file1"), "hello world\n");
        assert_eq!(tmp.read("file2"), "hello world\n");
    }

    #[test]
    fn output_errors() {
        let tmp = TempDir::new();

        sh("echo \"hello world\" > \"inexistent-folder/file.txt\"").cwd(tmp.path()).expect_fatal("ENOENT: no such file or directory, open");

        for operator in [">", ">>"] {
            sh(format!("echo \"hello world\" 0{} /dev/null", operator)).expect_fatal("Unsupported file descriptor: \"0\"");
            sh(format!("echo \"hello world\" 3{} /dev/null", operator)).expect_fatal("Unsupported file descriptor: \"3\"");
        }
    }

    #[test]
    fn redirection_only_output() {
        let tmp = TempDir::new();

        tmp.write("file", "hello world\n");
        sh(format!("> \"{}\"", tmp.arg("file"))).expect_stdout("");
        assert_eq!(tmp.read("file"), "");

        tmp.write("file", "foo bar baz\n");
        sh(format!(">> \"{}\"", tmp.arg("file"))).expect_stdout("");
        assert_eq!(tmp.read("file"), "foo bar baz\n");
    }

    #[test]
    fn append() {
        let tmp = TempDir::new();
        tmp.write("file", "foo bar baz\n");

        sh(format!("echo \"hello world\" >> \"{}\"", tmp.arg("file"))).expect_stdout("");
        assert_eq!(tmp.read("file"), "foo bar baz\nhello world\n");
    }

    #[test]
    fn dev_null() {
        sh("(echo foo > /dev/null) && echo bar").expect_stdout("bar\n");
        sh("(echo foo >> /dev/null) && echo bar").expect_stdout("bar\n");
        sh("echo-stdin < /dev/null").expect_stdout("\n");
    }

    #[test]
    fn fd_redirections() {
        sh("echo \"hello world\" >& 1").expect(0, "hello world\n", "");
        sh("echo \"hello world\" >& 2").expect(0, "", "hello world\n");
        sh("echo \"hello world\" 1>& 1").expect(0, "hello world\n", "");
        sh("echo \"hello world\" 1>& 2").expect(0, "", "hello world\n");
        sh(format!("{} 2>& 1", js("console.error(`hello world`)"))).expect(0, "hello world\n", "");
        sh(format!("{} 2>& 2", js("console.error(`hello world`)"))).expect(0, "", "hello world\n");
        sh("echo \"hello world\" >& 1 >& 2").expect(0, "hello world\n", "hello world\n");
    }

    #[test]
    fn fd_redirections_follow_previous_redirections() {
        let tmp = TempDir::new();
        let program = js("console.log(`foo`), console.error(`bar`)");

        sh(format!("{} > \"{}\" 2>&1", program, tmp.arg("file"))).expect(0, "", "");
        assert_eq!(tmp.read("file"), "foo\nbar\n");

        sh(format!("{} 2>&1 > \"{}\"", program, tmp.arg("file"))).expect(0, "bar\n", "");
        assert_eq!(tmp.read("file"), "foo\n");
    }

    #[test]
    fn fd_redirection_errors() {
        sh("echo \"hello world\" 0>& 1").expect_fatal("Unsupported file descriptor: \"0\"");
        sh("echo \"hello world\" 3>& 1").expect_fatal("Unsupported file descriptor: \"3\"");

        let tmp = TempDir::new();
        sh("echo \"hello world\" >& 42 && echo OK || echo KO").cwd(tmp.path()).expect(0, "KO\n", "Bad file descriptor: \"42\"\n");
        sh("echo \"hello world\" >& 0 && echo OK || echo KO").cwd(tmp.path()).expect(0, "KO\n", "Bad file descriptor: \"0\"\n");
    }

    #[test]
    fn slow_targets_are_flushed() {
        let tmp = TempDir::new();

        for (redirection, write) in [(">", "stdout"), ("2>", "stderr")] {
            let output = sh(format!("write-a-lot {} \"{}\"", redirection, tmp.arg("file"))).configure(move |options| {
                options.with_builtin("write-a-lot", move |_args, context| {
                    let stream = match write {
                        "stdout" => context.stdout.clone(),
                        _ => context.stderr.clone(),
                    };

                    for _ in 0..100 {
                        stream.write_all(&[0u8; 1024]).unwrap();
                    }

                    Ok(0)
                })
            }).output();

            assert_eq!(output.exit_code, 0);
            assert_eq!(std::fs::metadata(tmp.join("file")).unwrap().len(), 100 * 1024);
        }

        sh(format!("{} > \"{}\" > \"{}\"", js("process.stdout.write(`x`.repeat(1024 * 1024))"), tmp.arg("file1"), tmp.arg("file2"))).expect_stdout("");
        assert_eq!(tmp.read("file1").len(), 1024 * 1024);
        assert_eq!(tmp.read("file2").len(), 1024 * 1024);
    }
}

mod pipelines {
    use super::*;

    const UPPERCASE: &str = "process.stdin.on(\"data\", data => process.stdout.write(data.toString().toUpperCase()))";
    const BRACES: &str = "process.stdin.on(\"data\", data => process.stdout.write(data.toString().replace(/./g, $0 => `{${$0}}`)))";

    #[test]
    fn pipes() {
        sh(format!("echo hello world | {}", js(UPPERCASE))).expect_stdout("HELLO WORLD\n");
        sh(format!("{} | test-builtin", js("process.stdout.write(\"abcdefgh\\n\");"))).expect_stdout("aceg\n");
        sh(format!("echo hello world | {} | {}", js(UPPERCASE), js(BRACES))).expect_stdout("{H}{E}{L}{L}{O}{ }{W}{O}{R}{L}{D}\n");
        sh(format!("{} | {} | {}", js("process.stdout.write(\"hello world\\n\")"), js(UPPERCASE), js(BRACES))).expect_stdout("{H}{E}{L}{L}{O}{ }{W}{O}{R}{L}{D}\n");
        sh("echo abcdefghijkl | test-builtin | test-builtin").expect_stdout("aei\n");
        sh(format!("{} | echo-stdin", js("process.stdout.write(\"Hello World\");"))).expect_stdout("Hello World\n");
        sh(format!("{} | echo-stdin", js("process.stderr.write(\"Hello World\");"))).expect(0, "\n", "Hello World");
    }

    #[test]
    fn pipes_with_stderr() {
        sh(format!("{} |& echo-stdin", js("process.stdout.write(\"Hello World\");"))).expect_stdout("Hello World\n");
        sh(format!("{} |& echo-stdin", js("process.stderr.write(\"Hello World\");"))).expect_stdout("Hello World\n");
    }

    #[test]
    fn exit_code_of_the_last_command() {
        sh("false | true").expect(0, "", "");
        sh("true | false").expect(1, "", "");
    }

    #[test]
    fn non_final_segments_are_isolated() {
        let tmp = TempDir::new();
        tmp.mkdir("sub");

        sh("cd sub | true; pwd").cwd(tmp.path()).expect_stdout(&format!("{}\n", tmp.path().display()));
        sh("true | cd sub; pwd").cwd(tmp.path()).expect_stdout(&format!("{}\n", tmp.join("sub").display()));
        sh("FOO=1; unset FOO | true; echo $FOO").expect_stdout("1\n");
    }

    #[cfg(unix)]
    #[test]
    fn pipe_into_group() {
        sh(format!("{} | {{ cat; }}", js("process.stdout.write(\"hello world\")"))).expect_stdout("hello world");
    }

    #[cfg(unix)]
    #[test]
    fn consumers_closing_early() {
        let tmp = TempDir::new();
        tmp.write("file", vec![b'x'; 4 * 1024 * 1024]);

        sh(format!("< \"{}\" | head -c 1", tmp.arg("file"))).expect_stdout("x");
    }

    #[test]
    fn builtin_consumers_closing_early() {
        let tmp = TempDir::new();
        tmp.write("file", vec![b'x'; 4 * 1024 * 1024]);

        let start = Instant::now();
        sh(format!("< \"{}\" | true", tmp.arg("file"))).expect_stdout("");
        sh(format!("< \"{}\" | echo ok", tmp.arg("file"))).expect_stdout("ok\n");
        assert!(start.elapsed() < Duration::from_secs(5));

        // The producers may fail to write into the closed pipe, like with any
        // other shell; what matters is that the pipeline doesn't hang
        for command in [format!("{} >&1 | echo ok", js("process.stdout.write(\"hello world\")")), format!("{} 2>&1 | echo ok", js("process.stderr.write(\"hello world\")"))] {
            let output = sh(command).output();
            assert_eq!((output.exit_code, output.stdout.as_str()), (0, "ok\n"));
        }
    }

    #[test]
    fn producers_keep_running_after_consumers_close() {
        let tmp = TempDir::new();
        let producer = js(&format!("process.stdout.end(); setTimeout(() => require(\"fs\").writeFileSync({:?}, \"done\"), 200);", tmp.arg("file")));

        sh(format!("{} | true", producer)).expect_stdout("");
        assert_eq!(tmp.read("file"), "done");
    }

    #[test]
    fn piped_redirection_only_stdin_fd() {
        sh(format!("{} | <&0", js("process.stdout.write(\"hello world\")"))).expect_stdout("hello world");
    }

    const ENDLESS_PRODUCER: &str = "process.stdout.on(\"error\", error => { if (error.code === \"EPIPE\") process.exit(0); throw error; }); const chunk = \"x\".repeat(1024); function write() { while (process.stdout.write(chunk)); process.stdout.once(\"drain\", write); } write(); setTimeout(() => process.exit(2), 5000);";

    #[test]
    fn unused_pipeline_inputs_are_closed() {
        let tmp = TempDir::new();

        for consumer in ["> \"{}\"", "( > \"{}\" )", "{ > \"{}\"; }"] {
            let start = Instant::now();
            sh(format!("{} | {}", js(ENDLESS_PRODUCER), consumer.replace("{}", &tmp.arg("file")))).expect(0, "", "");
            assert!(start.elapsed() < Duration::from_secs(4), "{} took too long", consumer);
        }
    }

    #[cfg(unix)]
    #[test]
    fn used_pipeline_inputs_are_kept() {
        let tmp = TempDir::new();
        let producer = js("process.stdout.write(\"hello world\")");

        sh(format!("{} | ( > \"{}\"; cat )", producer, tmp.arg("file"))).expect_stdout("hello world");
        assert_eq!(tmp.read("file"), "");

        sh(format!("{} | ( > \"{}\"; cat ) > \"{}\"", producer, tmp.arg("file"), tmp.arg("output"))).expect_stdout("");
        assert_eq!(tmp.read("file"), "");
        assert_eq!(tmp.read("output"), "hello world");

        sh(format!("{} | {{ > \"{}\"; cat; }} > \"{}\"", producer, tmp.arg("file"), tmp.arg("output2"))).expect_stdout("");
        assert_eq!(tmp.read("output2"), "hello world");
    }

    #[test]
    fn lists() {
        sh("false && echo yes || echo no").expect(0, "no\n", "");
        sh("false || echo no && echo yes").expect(0, "no\nyes\n", "");
        sh("false && echo yes || false && echo yes || echo no").expect(0, "no\n", "");
    }
}

mod globs {
    use super::*;

    fn files(tmp: &TempDir, names: &[&str]) {
        for name in names {
            tmp.write(name, "");
        }
    }

    #[test]
    fn asterisk() {
        let tmp = TempDir::new();
        files(&tmp, &["a.txt", "b.txt", "c.txt"]);

        sh("echo *").cwd(tmp.path()).expect_stdout("a.txt b.txt c.txt\n");
        sh("echo *.txt").cwd(tmp.path()).expect_stdout("a.txt b.txt c.txt\n");
    }

    #[test]
    fn globstar() {
        let tmp = TempDir::new();
        files(&tmp, &["a.txt", "foo/b.txt", "foo/bar/c.txt"]);

        sh("echo **").cwd(tmp.path()).expect_stdout("a.txt foo foo/b.txt foo/bar foo/bar/c.txt\n");
        sh("echo **/*.txt").cwd(tmp.path()).expect_stdout("a.txt foo/b.txt foo/bar/c.txt\n");
    }

    #[test]
    fn question_mark() {
        let tmp = TempDir::new();
        files(&tmp, &["a.txt", "ax.txt", "axxa.txt", "a.txtx"]);

        sh("echo a?.txt").cwd(tmp.path()).expect_stdout("ax.txt\n");
        sh("echo a??a.txt").cwd(tmp.path()).expect_stdout("axxa.txt\n");
        sh("echo a.txt?").cwd(tmp.path()).expect_stdout("a.txtx\n");
    }

    #[test]
    fn sequences() {
        let tmp = TempDir::new();
        files(&tmp, &["a1.txt", "a2.txt", "a3.txt", "foo.js", "foo.ts", "foo.cs"]);

        sh("echo a[23].txt").cwd(tmp.path()).expect_stdout("a2.txt a3.txt\n");
        sh("echo foo.[jt]s").cwd(tmp.path()).expect_stdout("foo.js foo.ts\n");
        sh("echo foo.[!jt]s").cwd(tmp.path()).expect_stdout("foo.cs\n");
        sh("echo foo.[^jt]s").cwd(tmp.path()).expect_stdout("foo.cs\n");
    }

    #[test]
    fn posix_classes() {
        let tmp = TempDir::new();
        files(&tmp, &["abc.txt", "foo.txt", "123.txt", "foo123.txt", "BAR.txt", "hello_world123.txt", "&434)hello.txt"]);

        #[cfg(not(windows))]
        files(&tmp, &["😀.txt"]);

        sh("echo +([[:alnum:]]).txt").cwd(tmp.path()).expect_stdout("123.txt BAR.txt abc.txt foo.txt foo123.txt\n");
        sh("echo +([[:alpha:]]).txt").cwd(tmp.path()).expect_stdout("BAR.txt abc.txt foo.txt\n");
        sh("echo +([[:ascii:]]).txt").cwd(tmp.path()).expect_stdout("&434)hello.txt 123.txt BAR.txt abc.txt foo.txt foo123.txt hello_world123.txt\n");
        sh("echo +([[:digit:]]).txt").cwd(tmp.path()).expect_stdout("123.txt\n");
        sh("echo +([[:lower:]]).txt").cwd(tmp.path()).expect_stdout("abc.txt foo.txt\n");
        sh("echo +([[:upper:]]).txt").cwd(tmp.path()).expect_stdout("BAR.txt\n");
        sh("echo +([[:word:]]).txt").cwd(tmp.path()).expect_stdout("123.txt BAR.txt abc.txt foo.txt foo123.txt hello_world123.txt\n");
        sh("echo +([[:xdigit:]]).txt").cwd(tmp.path()).expect_stdout("123.txt abc.txt\n");
    }

    #[test]
    fn extglobs() {
        let tmp = TempDir::new();
        files(&tmp, &["f.txt", "fo.txt", "foo.txt", "fooo.txt"]);

        sh("echo f@(o).txt").cwd(tmp.path()).expect_stdout("fo.txt\n");
        sh("echo f*(o).txt").cwd(tmp.path()).expect_stdout("f.txt fo.txt foo.txt fooo.txt\n");
        sh("echo f+(o).txt").cwd(tmp.path()).expect_stdout("fo.txt foo.txt fooo.txt\n");
        sh("echo f?(o).txt").cwd(tmp.path()).expect_stdout("f.txt fo.txt\n");
        sh("echo f!(o).txt").cwd(tmp.path()).expect_stdout("f.txt\n");
    }

    #[test]
    fn braces() {
        let tmp = TempDir::new();
        files(&tmp, &["a.txt", "b.txt", "c.txt", "foo.js", "foo.ts", "foo.vue", "cbaxbc.txt", "cbstbc.txt", "ftaxwy.txt", "abc.txt", "acd.txt", "ade.txt", "aef.txt"]);

        sh("echo {a,b}.txt").cwd(tmp.path()).expect_stdout("a.txt b.txt\n");
        sh("echo {cb,ft}{ax,st}{bc,wy}.txt").cwd(tmp.path()).expect_stdout("cbaxbc.txt cbstbc.txt ftaxwy.txt\n");
        sh("echo a{bc,{cd,{de,ef}}}.txt").cwd(tmp.path()).expect_stdout("abc.txt acd.txt ade.txt aef.txt\n");
    }

    #[test]
    fn regexp_classes() {
        let tmp = TempDir::new();
        files(&tmp, &["abcd.txt", "abcdxyz.txt", "12345.txt", "0123456789.txt", "abcdxyz0123456789.txt"]);

        sh("echo +([a-d]).txt").cwd(tmp.path()).expect_stdout("abcd.txt\n");
        sh("echo +([1-5]).txt").cwd(tmp.path()).expect_stdout("12345.txt\n");
        sh("echo +([a-d])+([x-z])+([0-9]).txt").cwd(tmp.path()).expect_stdout("abcdxyz0123456789.txt\n");
    }

    #[test]
    fn regexp_groups() {
        let tmp = TempDir::new();
        files(&tmp, &["ab12.txt", "pq56.txt", "xy89.txt", "foox1.txt", "fooxa1.txt", "fooxb1.txt", "fooy1.txt", "fooya1.txt", "fooyb1.txt"]);

        sh("echo (ab|xy)(12|89).txt").cwd(tmp.path()).expect_stdout("ab12.txt xy89.txt\n");
        sh("echo foo(x!(a)|y!(b))1.txt").cwd(tmp.path()).expect_stdout("foox1.txt fooxb1.txt fooy1.txt fooya1.txt\n");
    }

    #[test]
    fn no_matches() {
        let tmp = TempDir::new();

        sh("echo * && echo OK || echo KO").cwd(tmp.path()).expect(0, "KO\n", "No matches found: \"*\"\n");

        let output = sh("echo {foo,bar}").cwd(tmp.path()).output();
        assert_eq!(output.exit_code, 1);
        assert!(output.stderr.contains("Note: Brace expansion of arbitrary strings isn't currently supported. For more details, please read this issue: https://github.com/yarnpkg/berry/issues/22"));

        let output = sh("echo *").cwd(tmp.path()).output();
        assert_eq!(output.exit_code, 1);
        assert!(!output.stderr.contains("Note: Brace expansion"));
    }

    #[test]
    fn directories() {
        let tmp = TempDir::new();
        files(&tmp, &["a.txt", "b.txt", "c.txt"]);
        tmp.mkdir("d");
        tmp.mkdir("e");

        sh("echo *").cwd(tmp.path()).expect_stdout("a.txt b.txt c.txt d e\n");
    }

    #[test]
    fn integrations() {
        let tmp = TempDir::new();
        files(&tmp, &["subdir/a.txt", "subdir/b.txt", "subdir/c.txt", "1234/a.txt", "1234/b.txt", "1234/c.txt"]);

        sh("echo $DIRNAME/*").cwd(tmp.path()).env(&[("DIRNAME", "subdir")]).expect_stdout("subdir/a.txt subdir/b.txt subdir/c.txt\n");
        sh("echo ${DIRNAME}/*").cwd(tmp.path()).env(&[("DIRNAME", "subdir")]).expect_stdout("subdir/a.txt subdir/b.txt subdir/c.txt\n");
        sh("echo $(echo subdir)/*").cwd(tmp.path()).expect_stdout("subdir/a.txt subdir/b.txt subdir/c.txt\n");
        sh("echo $(( 1000 + 234 ))/*").cwd(tmp.path()).expect_stdout("1234/a.txt 1234/b.txt 1234/c.txt\n");
    }
}

mod calculations {
    use super::*;

    #[test]
    fn integers() {
        sh("echo $(( 1 ))").expect_stdout("1\n");
        sh("echo $(( 134 ))").expect_stdout("134\n");
        sh("echo $(( 5693 ))").expect_stdout("5693\n");
        sh("echo $(( 5.93 ))").expect_fatal("Invalid number: \"5.93\", only integers are allowed");
    }

    #[test]
    fn operations() {
        sh("echo $(( 1 + 2 -4 ))").expect_stdout("-1\n");
        sh("echo $(( 134 / 3 ))").expect_stdout("44\n");
        sh("echo $(( -134 / 3 ))").expect_stdout("-44\n");
        sh("echo $(( 4 * (2 + 3) * 5 ))").expect_stdout("100\n");
        sh("echo $(( 999999999999 * 999999999999 ))").expect_stdout("9.99999999998e+23\n");
        sh("echo $(( 4 * 2 + 3 * 5 ))").expect_stdout("23\n");
        sh("echo $(( 1 / 0 )) && echo OK || echo KO").expect(0, "KO\n", "Division by zero\n");
    }

    #[test]
    fn left_associativity() {
        sh("echo $(( 7 - 2 - 3 ))").expect_stdout("2\n");
        sh("echo $(( 32 / 4 / 8 ))").expect_stdout("1\n");
        sh("echo $(( 32 + 64 * 2 / 4 / 8 - 9 ))").expect_stdout("27\n");
    }

    #[test]
    fn arguments() {
        sh("echo $(( $0 + 2 ))").args(&["3"]).expect_stdout("5\n");
        sh("echo $(( $0 / $1 ))").args(&["9", "3"]).expect_stdout("3\n");
    }

    #[test]
    fn variables() {
        let run = |command: &str| sh(command)
            .variables(&[("three", "3"), ("four", "4"), ("notDeepEnough", "four"), ("isThisDeepEnough", "notDeepEnough")])
            .env(&[("one", "1"), ("two", "2")]);

        run("echo $(( $three + 2 ))").expect_stdout("5\n");
        run("echo $(( $four * $two ))").expect_stdout("8\n");
        run("echo $(( three + one ))").expect_stdout("4\n");
        run("echo $((isThisDeepEnough+ one))").expect_stdout("5\n");

        sh("a=a; echo $(( a ))").expect_fatal("Too many indirections");
    }
}

mod background_jobs {
    use super::*;

    #[test]
    fn tty_output() {
        let output = sh("echo foo & echo bar").tty().output();

        assert!(strip_ansi(&output.stdout).contains("Job [1], 'echo foo' has ended"), "{:?}", output.stdout);
        assert!(strip_ansi(&output.stdout).contains("[1] foo"), "{:?}", output.stdout);
        assert_eq!(strip_ansi(&output.stderr), "");
        assert_eq!(output.exit_code, 0);
    }

    #[test]
    fn raw_output() {
        let output = sh("echo foo & echo bar").output();

        assert_eq!(strip_ansi(&output.stdout), output.stdout);
        assert!(!output.stdout.contains("Job [1], 'echo foo' has ended"));
        assert!(!output.stdout.contains("[1] foo"));
        assert!(output.stdout.contains("foo\n"));
        assert!(output.stdout.contains("bar\n"));
        assert_eq!(output.stderr, "");
        assert_eq!(output.exit_code, 0);
    }

    #[test]
    fn errors() {
        let output = sh("echo $THIS_VARIABLE_DOES_NOT_EXIST &").tty().output();

        assert!(strip_ansi(&output.stdout).contains("Job [1], 'echo ${THIS_VARIABLE_DOES_NOT_EXIST}' has ended"), "{:?}", output.stdout);
        assert!(strip_ansi(&output.stderr).contains("[1] Unbound variable \"THIS_VARIABLE_DOES_NOT_EXIST\""), "{:?}", output.stderr);
        assert_eq!(output.exit_code, 0);
    }

    #[test]
    fn partial_lines() {
        let output = sh(format!("{} &", js("process.stdout.write(\"foo\")"))).tty().output();
        assert!(strip_ansi(&output.stdout).contains("[1] foo\n"), "{:?}", output.stdout);
    }

    #[test]
    fn whole_command_lines() {
        let output = sh("sleep 0.2 && echo foo & echo bar").output();
        assert_eq!(output.stdout, "bar\nfoo\n");
    }

    #[test]
    fn waits_for_jobs() {
        let start = Instant::now();
        sh("sleep 0.4 && echo foo").expect_stdout("foo\n");
        assert!(start.elapsed() >= Duration::from_millis(400));

        let start = Instant::now();
        sh("sleep 0.4 & echo foo").expect_stdout("foo\n");
        assert!(start.elapsed() >= Duration::from_millis(400));
    }

    #[test]
    fn wait_builtin() {
        sh("sleep 0.2 && echo foo & wait; echo bar").expect_stdout("foo\nbar\n");
        sh("wait").expect_stdout("");
        sh("wait %1").expect(1, "", "wait: waiting for specific jobs isn't supported\n");
    }
}

mod builtins {
    use super::*;

    #[test]
    fn cd_errors() {
        let tmp = TempDir::new();
        tmp.write("file", "");

        sh("cd file && echo OK || echo KO").cwd(tmp.path()).expect(0, "KO\n", "cd: not a directory: file\n");
        sh("cd doesnt-exist && echo OK || echo KO").cwd(tmp.path()).expect(0, "KO\n", "cd: no such file or directory: doesnt-exist\n");
    }

    #[test]
    fn cd_and_pwd() {
        let tmp = TempDir::new();
        tmp.mkdir("foo/bar");

        sh("cd foo/bar && pwd && cd .. && pwd").cwd(tmp.path()).expect_stdout(&format!("{}\n{}\n", tmp.join("foo/bar").display(), tmp.join("foo").display()));
        sh(format!("cd foo && {}", js("process.stdout.write(process.cwd())"))).cwd(tmp.path()).expect_stdout(&tmp.join("foo").display().to_string());
    }

    #[test]
    fn sleep_errors() {
        sh("sleep && echo OK || echo KO").expect(0, "KO\n", "sleep: missing operand\n");
        sh("sleep invalid && echo OK || echo KO").expect(0, "KO\n", "sleep: invalid time interval 'invalid'\n");
    }

    #[test]
    fn unset() {
        sh("FOO=bar; unset FOO; echo $FOO").expect(1, "", "Unbound variable \"FOO\"\n");
        sh("A=1 B=2; unset A B; echo $A; echo $B").expect(1, "", "Unbound variable \"A\"\nUnbound variable \"B\"\n");
    }

    #[test]
    fn custom_builtins_override_defaults() {
        sh("echo hello").configure(|options| options.with_builtin("echo", |args, context| {
            let _ = context.stdout.write_str(&format!("custom {}\n", args.join(" ")));
            Ok(0)
        })).expect_stdout("custom hello\n");
    }
}

mod interrupts {
    use super::*;

    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn interrupts_stop_the_execution() {
        let interrupted = Arc::new(AtomicBool::new(false));
        let flag = interrupted.clone();

        let output = sh("echo foo; interrupt; echo bar").configure(move |options| {
            options
                .with_builtin("interrupt", move |_args, _context| {
                    flag.store(true, Ordering::SeqCst);
                    Ok(0)
                })
                .with_interrupt(Arc::new(move || interrupted.load(Ordering::SeqCst).then_some(130)))
        }).output();

        assert_eq!(output.exit_code, 130);
        assert_eq!(output.stdout, "foo\n");
    }

    #[test]
    fn interrupts_stop_sleeps() {
        let start = Instant::now();

        let output = sh("sleep 10; echo bar").configure(move |options| {
            options.with_interrupt(Arc::new(move || (start.elapsed() > Duration::from_millis(100)).then_some(130)))
        }).output();

        assert_eq!(output.exit_code, 130);
        assert_eq!(output.stdout, "");
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
