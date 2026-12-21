import {npath, ppath, xfs}             from '@yarnpkg/fslib';
import {delimiter}                     from 'path';

import {interrupt, spawnInterruptible} from '../../../pkg-tests-core/sources/utils/exec';
import {testIf}                        from '../../../pkg-tests-core/sources/utils/tests';

const spawnYarn = (yarnBinary: string, path: string, args: Array<string>) => {
  const nativePath = npath.fromPortablePath(path);

  const child = spawnInterruptible(yarnBinary, args, {
    cwd: nativePath,
    detached: process.platform !== `win32`,
    stdio: [`ignore`, `pipe`, `pipe`],
    env: {
      ...process.env,
      HOME: npath.dirname(nativePath),
      USERPROFILE: npath.dirname(nativePath),
      PATH: `${nativePath}/bin${delimiter}${process.env.PATH}`,
      YARN_IS_TEST_ENV: `true`,
      YARN_GLOBAL_FOLDER: `${nativePath}/.yarn/global`,
      YARN_ENABLE_TELEMETRY: `0`,
      YARN_ENABLE_PROGRESS_BARS: `false`,
      FORCE_COLOR: `0`,
      NODE_OPTIONS: ``,
    },
  });

  let stdout = ``;
  child.stdout?.on(`data`, (data: Buffer) => {
    stdout += data.toString();
  });

  const closed = new Promise<number | null>(resolve => {
    child.on(`close`, code => resolve(code));
  });

  return {child, closed, getStdout: () => stdout};
};

const waitFor = async (check: () => boolean, timeout = 10000) => {
  const start = Date.now();
  while (!check()) {
    if (Date.now() - start > timeout)
      throw new Error(`Timeout`);

    await new Promise(resolve => setTimeout(resolve, 50));
  }
};

describe(`Features`, () => {
  describe(`Portable shell`, () => {
    test(
      `it should expose the arguments of the script as positional parameters`,
      makeTemporaryEnv({
        scripts: {
          foo: `echo "[$0]" "[$1]" "[$#]"`,
        },
      }, async ({run}) => {
        await run(`install`);

        await expect(run(`run`, `foo`, `hello`, `world`)).resolves.toMatchObject({
          stdout: `[hello] [world] [2]\n`,
        });
      }),
    );

    test(
      `it should append the arguments to the scripts that don't reference them, without splitting them`,
      makeTemporaryEnv({
        scripts: {
          foo: `node -p "JSON.stringify(process.argv.slice(1))"`,
        },
      }, async ({run}) => {
        await run(`install`);

        await expect(run(`run`, `foo`, `hello world`, `$HOME`, `*`)).resolves.toMatchObject({
          stdout: `["hello world","$HOME","*"]\n`,
        });
      }),
    );

    test(
      `it should support variables, environment assignments, and command substitutions`,
      makeTemporaryEnv({
        scripts: {
          foo: `FOO=hello node -p "process.env.FOO" && echo \${BAR:-default} $(echo substituted) $(( 1 + 2 ))`,
        },
      }, async ({run}) => {
        await run(`install`);

        await expect(run(`run`, `foo`)).resolves.toMatchObject({
          stdout: `hello\ndefault substituted 3\n`,
        });
      }),
    );

    test(
      `it should expand globs`,
      makeTemporaryEnv({
        scripts: {
          foo: `echo *.txt`,
        },
      }, async ({path, run}) => {
        await xfs.writeFilePromise(ppath.join(path, `b.txt`), ``);
        await xfs.writeFilePromise(ppath.join(path, `a.txt`), ``);
        await xfs.writeFilePromise(ppath.join(path, `c.md`), ``);

        await run(`install`);

        await expect(run(`run`, `foo`)).resolves.toMatchObject({
          stdout: `a.txt b.txt\n`,
        });
      }),
    );

    test(
      `it should support pipes and redirections`,
      makeTemporaryEnv({
        scripts: {
          foo: `echo hello > out.txt && node -e "process.stdin.pipe(process.stdout)" < out.txt | node -p "require('fs').readFileSync(0, 'utf8').toUpperCase()"`,
        },
      }, async ({path, run}) => {
        await run(`install`);

        await expect(run(`run`, `foo`)).resolves.toMatchObject({
          stdout: `HELLO\n\n`,
        });

        await expect(xfs.readFilePromise(ppath.join(path, `out.txt`), `utf8`)).resolves.toEqual(`hello\n`);
      }),
    );

    test(
      `it should keep track of the working directory`,
      makeTemporaryEnv({
        scripts: {
          foo: `cd sub && node -p "process.cwd() === process.env.PWD ? process.cwd() : 'mismatch'"`,
        },
      }, async ({path, run}) => {
        await xfs.mkdirPromise(ppath.join(path, `sub`));

        await run(`install`);

        await expect(run(`run`, `foo`)).resolves.toMatchObject({
          stdout: `${npath.fromPortablePath(ppath.join(path, `sub`))}\n`,
        });
      }),
    );

    test(
      `it should report the commands that can't be found`,
      makeTemporaryEnv({
        scripts: {
          foo: `this-command-does-not-exist`,
        },
      }, async ({run}) => {
        await run(`install`);

        await expect(run(`run`, `foo`)).rejects.toMatchObject({
          code: 127,
          stderr: `command not found: this-command-does-not-exist\n`,
        });
      }),
    );

    test(
      `it should report the syntax errors`,
      makeTemporaryEnv({
        scripts: {
          foo: `echo "unterminated`,
        },
      }, async ({run}) => {
        await run(`install`);

        await expect(run(`run`, `foo`)).rejects.toMatchObject({
          code: 1,
          stderr: expect.stringContaining(`Syntax error in the script`),
        });
      }),
    );

    test(
      `it should run the scripts of yarn exec`,
      makeTemporaryEnv({}, async ({run}) => {
        await run(`install`);

        await expect(run(`exec`, `echo $0 && echo $1`, `hello`, `world`)).resolves.toMatchObject({
          stdout: `hello\nworld\n`,
        });
      }),
    );

    test(
      `it should run the build scripts`,
      makeTemporaryEnv({
        scripts: {
          postinstall: `echo "$npm_lifecycle_event" > postinstall.log`,
        },
      }, async ({path, run}) => {
        await run(`install`);

        await expect(xfs.readFilePromise(ppath.join(path, `postinstall.log`), `utf8`)).resolves.toEqual(`postinstall\n`);
      }),
    );

    test(
      `it should stop the script when interrupted`,
      makeTemporaryEnv({
        scripts: {
          foo: `echo ready && sleep 60 && echo not-reached`,
        },
      }, async ({path, run, yarnBinary}) => {
        await run(`install`);

        const proc = spawnYarn(yarnBinary, path, [`run`, `foo`]);
        await waitFor(() => proc.getStdout().includes(`ready`));

        await interrupt(proc.child);

        await expect(proc.closed).resolves.toEqual(130);
        expect(proc.getStdout()).not.toContain(`not-reached`);
      }),
    );

    testIf(
      `sigterm`,
      `it should let the running command handle the interruption, and forward its exit code`,
      makeTemporaryEnv({
        scripts: {
          foo: `node signal-test.js`,
        },
      }, async ({path, run, yarnBinary}) => {
        await xfs.writeFilePromise(ppath.join(path, `signal-test.js`), [
          `process.on("SIGINT", () => {`,
          `  process.stdout.write("SIGINT handled\\n");`,
          `  process.exit(42);`,
          `});`,
          `process.stdout.write("ready\\n");`,
          `setInterval(() => {}, 1000);`,
        ].join(`\n`));

        await run(`install`);

        const proc = spawnYarn(yarnBinary, path, [`run`, `foo`]);
        await waitFor(() => proc.getStdout().includes(`ready`));

        // Like terminals do when their user presses Ctrl-C
        await interrupt(proc.child, {group: true});

        await expect(proc.closed).resolves.toEqual(42);
        expect(proc.getStdout()).toContain(`SIGINT handled`);
      }),
    );
  });
});
