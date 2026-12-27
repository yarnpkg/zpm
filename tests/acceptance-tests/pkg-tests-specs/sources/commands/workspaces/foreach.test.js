const {npath, ppath, xfs} = require(`@yarnpkg/fslib`);

const {
  exec: {execFile},
  fs: {writeJson, writeFile, PRINT_CWD},
  tests: {testIf, setPackageWhitelist, FEATURE_CHECKS},
} = require(`pkg-tests-core`);

const forEachVerboseDone = FEATURE_CHECKS.forEachVerboseDone
  ? []
  : [`Done\n`];

async function setupWorkspaces(path) {
  await writeFile(`${path}/mutexes/workspace-a`, ``);
  await writeFile(`${path}/mutexes/workspace-b`, ``);

  await writeFile(`${path}/packages/workspace-a/server.js`, getClientContent(`${path}/mutexes/workspace-a`, `PING`));
  await writeJson(`${path}/packages/workspace-a/package.json`, {
    name: `workspace-a`,
    version: `1.0.0`,
    scripts: {
      print: `echo Test Workspace A`,
      start: `node server.js`,
      testExit: `exit 0`,
    },
  });

  await writeFile(`${path}/packages/workspace-b/client.js`, getClientContent(`${path}/mutexes/workspace-b`, `PONG`));
  await writeJson(`${path}/packages/workspace-b/package.json`, {
    name: `workspace-b`,
    version: `1.0.0`,
    scripts: {
      print: `echo Test Workspace B`,
      start: `node client.js`,
      testExit: `exit 1`,
    },
    dependencies: {
      [`workspace-a`]: `workspace:*`,
      [`workspace-c`]: `workspace:*`,
    },
  });

  await writeJson(`${path}/packages/workspace-c/package.json`, {
    name: `workspace-c`,
    version: `1.0.0`,
    scripts: {
      print: `echo Test Workspace C`,
    },
    workspaces: [`packages/*`],
    dependencies: {
      [`workspace-a`]: `workspace:*`,
    },
  });

  await writeJson(`${path}/packages/workspace-c/packages/workspace-d/package.json`, {
    name: `workspace-d`,
    version: `1.0.0`,
    workspaces: [`packages/*`],
    scripts: {
      print: `echo Test Workspace D`,
    },
    dependencies: {
      [`workspace-b`]: `workspace:*`,
    },
  });

  await writeJson(`${path}/packages/workspace-c/packages/workspace-d/packages/workspace-e/package.json`, {
    name: `workspace-e`,
    version: `1.0.0`,
    scripts: {
      print: `echo Test Workspace E`,
    },
    dependencies: {
      [`workspace-d`]: `workspace:*`,
    },
  });

  await writeJson(`${path}/packages/workspace-c/packages/workspace-f/package.json`, {
    name: `workspace-f`,
    version: `1.0.0`,
    scripts: {
      print: `echo Test Workspace F`,
    },
    dependencies: {
      [`workspace-e`]: `workspace:*`,
    },
  });

  await writeJson(`${path}/packages/workspace-c/packages/workspace-g/package.json`, {
    name: `workspace-g`,
    version: `1.0.0`,
    scripts: {
      print: `echo Test Workspace G`,
      'g:echo': `echo Test Workspace G`,
    },
    dependencies: {},
  });
}

describe(`Commands`, () => {
  describe(`workspace foreach`, () => {
    testIf(
      `forEachWorktree`,
      `should run on current and descendant workspaces when --worktree is set`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--worktree`, `run`, `print`, {cwd: `${path}/packages/workspace-c`})).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `Test Workspace C\n`,
              `Test Workspace D\n`,
              `Test Workspace E\n`,
              `Test Workspace F\n`,
              `Test Workspace G\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    testIf(
      `forEachWorktree`,
      `should support self referencing workspaces field`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`.`],
        },
        async ({path, run}) => {
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--worktree`, `exec`, `echo`, `42`)).resolves.toMatchObject({
            code: 0,
            stderr: ``,
            stdout: [
              `42\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should stop quietly when its output is closed early`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`, `packages/*/packages/*`],
        },
        async ({path, run, yarnBinary}) => {
          await setupWorkspaces(path);
          await run(`install`);

          // `head` exits after the first line, so the remaining workspaces
          // write into a closed pipe
          const {stdout, stderr} = await execFile(process.platform === `win32` ? `sh` : `/bin/sh`, [`-c`, `"$YARN" workspaces foreach --all exec ${PRINT_CWD} | head -n1`], {
            cwd: npath.fromPortablePath(path),
            env: {...process.env, YARN: yarnBinary, YARN_ENABLE_TELEMETRY: `0`, RUST_BACKTRACE: `0`},
          });

          expect(stdout).toEqual(`${npath.fromPortablePath(path)}\n`);
          expect(stderr).not.toMatch(/panicked/);
        },
      ),
    );

    test(
      `should execute 'node' command`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`, `packages/*/packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `node`, `-p`, `require("./package.json").name ?? "root"`)).resolves.toMatchObject({
            code: 0,
            stderr: ``,
            stdout: [
              `root\n`,
              `workspace-a\n`,
              `workspace-b\n`,
              `workspace-c\n`,
              `workspace-d\n`,
              `workspace-e\n`,
              `workspace-f\n`,
              `workspace-g\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should run scripts in parallel and interlace the output when run with --parallel --interlaced`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`, `packages/*/packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          const {code, stdout, stderr} = await run(`workspaces`, `foreach`, `--all`, `--parallel`, `--interlaced`, `--jobs`, `2`, `run`, `start`);

          const lines = stdout.trim().split(`\n`);
          const firstLine = lines[0];

          let isInterlaced = false;

          if (!FEATURE_CHECKS.forEachVerboseDone)
            expect(lines.pop()).toEqual(`Done`);

          expect(lines.length).toBeGreaterThan(0);
          expect(code).toBe(0);
          expect(stderr).toBe(``);

          for (let i = 1; i < lines.length / 2; i++)
            if (firstLine !== lines[i])
              isInterlaced = true;

          expect(isInterlaced).toBe(true);
        },
      ),
    );

    test(
      `should run scripts in parallel but following the topological order when run with --parallel --topological`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          const {code, stdout, stderr} = await run(`workspaces`, `foreach`, `--all`, `--parallel`, `--topological`, `--jobs`, `2`, `run`, `print`);

          const extractWorkspaces = output => {
            const relevantOutput = output.split(`\n`).filter(output => output.includes(`Test Workspace`));
            return relevantOutput.map(output => output.match(/Workspace (?<name>\w+)/).groups.name);
          };

          const order = extractWorkspaces(stdout);

          expect([...order].sort()).toEqual([`A`, `B`, `C`, `D`, `E`, `F`, `G`]);

          // G doesn't depend on anything and nothing depends on it: it starts
          // along with A, but C may start (and finish) before G is done. The
          // other workspaces form a chain (C depends on A, B on A and C, D on
          // B, E on D, F on E).
          expect(order.filter(name => name !== `G`)).toEqual([
            `A`,
            `C`,
            `B`,
            `D`,
            `E`,
            `F`,
          ]);

          expect({code, stderr}).toEqual({code: 0, stderr: ``});
        },
      ),
    );


    test(
      `should support combined short flags (-Apt)`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          const {code, stdout, stderr} = await run(`workspaces`, `foreach`, `-Apt`, `run`, `print`);

          const order = stdout.split(`\n`).filter(line => line.includes(`Test Workspace`)).map(line => line.match(/Workspace (?<name>\w+)/).groups.name);

          expect([...order].sort()).toEqual([`A`, `B`, `C`, `D`, `E`, `F`, `G`]);

          // Each workspace runs after its dependencies (B depends on A and C, C on A, D on B, E on D, F on E)
          for (const [dependency, dependent] of [[`A`, `C`], [`C`, `B`], [`B`, `D`], [`D`, `E`], [`E`, `F`]])
            expect(order.indexOf(dependency)).toBeLessThan(order.indexOf(dependent));

          expect({code, stderr}).toEqual({code: 0, stderr: ``});
        },
      ),
    );

    test(
      `should support the short flags of the selection options (-R, -W)`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `-Rt`, `run`, `print`, {cwd: `${path}/packages/workspace-b`})).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `Test Workspace A\n`,
              `Test Workspace C\n`,
              `Test Workspace B\n`,
              ...forEachVerboseDone,
            ].join(``),
          });

          await expect(run(`workspaces`, `foreach`, `-Wv`, `run`, `print`, {cwd: `${path}/packages/workspace-c/packages/workspace-d`})).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `[workspace-d]: Test Workspace D\n`,
              `[workspace-e]: Test Workspace E\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should preserve topological order through workspaces without the requested script`,
      makeTemporaryEnv(
        {private: true, workspaces: [`packages/*`]},
        async ({path, run}) => {
          await writeJson(`${path}/packages/a/package.json`, {
            name: `a`,
            version: `1.0.0`,
            dependencies: {b: `workspace:*`},
            scripts: {build: `echo a`},
          });
          await writeJson(`${path}/packages/b/package.json`, {
            name: `b`,
            version: `1.0.0`,
            devDependencies: {c: `workspace:*`},
          });
          await writeJson(`${path}/packages/c/package.json`, {
            name: `c`,
            version: `1.0.0`,
            scripts: {build: `echo c`},
          });

          await run(`install`);

          const build = async (flag, ...args) => {
            const {stdout} = await run(`workspaces`, `foreach`, `--all`, flag, `--followed-dependencies`, `prod`, ...args, `run`, `build`);
            return stdout.split(`\n`).filter(line => line === `a` || line === `c`);
          };

          expect(await build(`--topological-dev`)).toEqual([`c`, `a`]);
          expect(await build(`--topological`)).toEqual([`a`, `c`]);
          expect(await build(`--topological-dev`, `--exclude`, `b`)).toEqual([`a`, `c`]);
        },
      ),
    );

    test(
      `should order workspaces by dev dependencies too when run with --topological-dev`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await writeJson(`${path}/packages/workspace-a/package.json`, {
            name: `workspace-a`,
            version: `1.0.0`,
            scripts: {
              print: `echo Test Workspace A`,
            },
            devDependencies: {
              [`workspace-b`]: `workspace:*`,
            },
          });

          await writeJson(`${path}/packages/workspace-b/package.json`, {
            name: `workspace-b`,
            version: `1.0.0`,
            scripts: {
              print: `echo Test Workspace B`,
            },
          });

          await run(`install`);

          const expected = {
            code: 0,
            stderr: ``,
            stdout: [
              `Test Workspace B\n`,
              `Test Workspace A\n`,
              ...forEachVerboseDone,
            ].join(``),
          };

          await expect(run(`workspaces`, `foreach`, `--all`, `--topological-dev`, `run`, `print`)).resolves.toEqual(expected);

          // Unlike --topological, --topological-dev always follows dev dependencies
          await expect(run(`workspaces`, `foreach`, `--all`, `--topological-dev`, `--followed-dependencies`, `prod`, `run`, `print`)).resolves.toEqual(expected);
        },
      ),
    );

    test(
      `should list the selected workspaces without running the command when run with --dry-run`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--recursive`, `--topological`, `--dry-run`, `run`, `print`, {cwd: `${path}/packages/workspace-b`})).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `- packages/workspace-a\n`,
              `  workspace-a@workspace:packages/workspace-a\n`,
              `- packages/workspace-c\n`,
              `  workspace-c@workspace:packages/workspace-c\n`,
              `- packages/workspace-b\n`,
              `  workspace-b@workspace:packages/workspace-b\n`,
            ].join(``),
          });

          await expect(run(`workspaces`, `foreach`, `-An`, `exec`, `touch`, `marker`)).resolves.toMatchObject({
            code: 0,
            stderr: ``,
          });

          await expect(xfs.existsPromise(ppath.join(path, `marker`))).resolves.toEqual(false);
          await expect(xfs.existsPromise(ppath.join(path, `packages/workspace-a/marker`))).resolves.toEqual(false);
        },
      ),
    );

    test(
      `should prefix the output when run with one --verbose`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `--verbose`, `run`, `print`)).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `[workspace-a]: Test Workspace A\n`,
              `[workspace-b]: Test Workspace B\n`,
              `[workspace-c]: Test Workspace C\n`,
              `[workspace-d]: Test Workspace D\n`,
              `[workspace-e]: Test Workspace E\n`,
              `[workspace-f]: Test Workspace F\n`,
              `[workspace-g]: Test Workspace G\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should prefix the output and include timing information when run with -vv (two verbose levels)`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `-vv`, `run`, `print`)).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `[workspace-a]: Process started\n`,
              `[workspace-a]: Test Workspace A\n`,
              `[workspace-a]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-b]: Process started\n`,
              `[workspace-b]: Test Workspace B\n`,
              `[workspace-b]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-c]: Process started\n`,
              `[workspace-c]: Test Workspace C\n`,
              `[workspace-c]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-d]: Process started\n`,
              `[workspace-d]: Test Workspace D\n`,
              `[workspace-d]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-e]: Process started\n`,
              `[workspace-e]: Test Workspace E\n`,
              `[workspace-e]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-f]: Process started\n`,
              `[workspace-f]: Test Workspace F\n`,
              `[workspace-f]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-g]: Process started\n`,
              `[workspace-g]: Test Workspace G\n`,
              `[workspace-g]: Process exited (exit code 0)\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should not include the prefix or a ➤ character when run with --no-verbose`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `--no-verbose`, `run`, `print`)).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `Test Workspace A\n`,
              `Test Workspace B\n`,
              `Test Workspace C\n`,
              `Test Workspace D\n`,
              `Test Workspace E\n`,
              `Test Workspace F\n`,
              `Test Workspace G\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should only run the scripts on workspaces that match the --include list`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `-vv`, `--include`, `workspace-a`, `--include`, `packages/workspace-b`, `run`, `print`)).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `[workspace-a]: Process started\n`,
              `[workspace-a]: Test Workspace A\n`,
              `[workspace-a]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-b]: Process started\n`,
              `[workspace-b]: Test Workspace B\n`,
              `[workspace-b]: Process exited (exit code 0)\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should only run the scripts on workspaces that match the --include path list with globs`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `-vv`, `--include`, `packages/workspace-c/**`, `run`, `print`)).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `[workspace-c]: Process started\n`,
              `[workspace-c]: Test Workspace C\n`,
              `[workspace-c]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-d]: Process started\n`,
              `[workspace-d]: Test Workspace D\n`,
              `[workspace-d]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-e]: Process started\n`,
              `[workspace-e]: Test Workspace E\n`,
              `[workspace-e]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-f]: Process started\n`,
              `[workspace-f]: Test Workspace F\n`,
              `[workspace-f]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-g]: Process started\n`,
              `[workspace-g]: Test Workspace G\n`,
              `[workspace-g]: Process exited (exit code 0)\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should never run the scripts on workspaces that match the --exclude list`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `-vv`, `--exclude`, `workspace-a`, `--exclude`, `packages/workspace-b`, `run`, `print`)).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `[workspace-c]: Process started\n`,
              `[workspace-c]: Test Workspace C\n`,
              `[workspace-c]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-d]: Process started\n`,
              `[workspace-d]: Test Workspace D\n`,
              `[workspace-d]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-e]: Process started\n`,
              `[workspace-e]: Test Workspace E\n`,
              `[workspace-e]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-f]: Process started\n`,
              `[workspace-f]: Test Workspace F\n`,
              `[workspace-f]: Process exited (exit code 0)\n`,
              `\n`,
              `[workspace-g]: Process started\n`,
              `[workspace-g]: Test Workspace G\n`,
              `[workspace-g]: Process exited (exit code 0)\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should not fall into endless loop if foreach cmd is the same as lifecycle script name`,
      makeTemporaryEnv(
        {
          private: true,
          scripts: {
            print: `yarn workspaces foreach --all run print`,
          },
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`print`)).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `Test Workspace A\n`,
              `Test Workspace B\n`,
              `Test Workspace C\n`,
              `Test Workspace D\n`,
              `Test Workspace E\n`,
              `Test Workspace F\n`,
              `Test Workspace G\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    // Clipanion doesn't support this yet
    test.skip(
      `should throw an error when using --jobs without --parallel`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `--jobs`, `2`, `run`, `print`)).rejects.toThrow(/parallel must be set/);
        },
      ),
    );

    test(
      `should throw an error when using --jobs with a value lower than 1`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `--parallel`, `--jobs`, `0`, `run`, `print`)).rejects.toThrow(/to be at least 1 \(got 0\)/);
        },
      ),
    );

    test(
      `should start all the processes at once when --jobs is unlimited`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          const flagPath = ppath.join(path, `test`);
          await xfs.writeFilePromise(flagPath, ``);
          const nFlagPath = npath.fromPortablePath(flagPath);

          // When they start, each job validates that the flag file exists. If it does,
          // wait for 1s then removes it. The idea is that if the jobs aren't all running
          // in parallel, then the file will be removed before queued jobs start. The sleep
          // ensures we give a bit of time for all jobs to start.

          await run(`workspaces`, `foreach`, `--all`, `--parallel`, `--jobs`, `unlimited`, `-vv`, `node`, `-e`, `fs.readFileSync(${JSON.stringify(nFlagPath)}); setTimeout(() => {try {fs.unlinkSync(${JSON.stringify(nFlagPath)})} catch {}}, 1000)`);
        },
      ),
    );

    test(`can run on public workspaces only`, makeTemporaryEnv(
      {
        private: true,
        workspaces: [`packages/*`],
      },
      async ({path, run}) => {
        await writeJson(`${path}/packages/package-a/package.json`, {
          name: `workspace-a`,
          version: `1.0.0`,
          scripts: {
            print: `echo Test Workspace A`,
          },
        });

        await writeJson(`${path}/packages/package-b/package.json`, {
          name: `workspace-b`,
          version: `1.0.0`,
          private: true,
          scripts: {
            print: `echo Test Workspace B`,
          },
        });

        await writeJson(`${path}/packages/package-c/package.json`, {
          name: `workspace-c`,
          version: `1.0.0`,
          private: false,
          scripts: {
            print: `echo Test Workspace C`,
          },
        });

        await run(`install`);

        await expect(run(`workspaces`, `foreach`, `--all`, `--no-private`, `run`, `print`)).resolves.toEqual({
          code: 0,
          stderr: ``,
          stdout: [
            `Test Workspace A\n`,
            `Test Workspace C\n`,
            ...forEachVerboseDone,
          ].join(``),
        });
      },
    ));

    test(
      `should return correct exit code when encountered errors in running scripts`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);

          let code = 0;
          try {
            await run(`install`);
            await run(`workspaces`, `foreach`, `--all`, `run`, `testExit`);
          } catch (error) {
            ({code} = error);
          }

          expect(code).toBe(1);
        },
      ),
    );

    test(
      `should run execute global scripts even on workspaces that don't declare them`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
          scripts: {
            [`test:colon`]: `echo One execution`,
          },
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `--topological`, `run`, `test:colon`)).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `One execution\n`,
              `One execution\n`,
              `One execution\n`,
              `One execution\n`,
              `One execution\n`,
              `One execution\n`,
              `One execution\n`,
              `One execution\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should run set INIT_CWD to each individual workspace cwd even with global scripts`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
          scripts: {
            [`test:foo`]: `yarn workspaces foreach --all run test:bar`,
            [`test:bar`]: `node -p 'require("path").relative(process.cwd(), process.argv[1]).replace(/\\\\/g, "/")' "$INIT_CWD"`,
          },
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`test:foo`)).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `\n`,
              `packages/workspace-a\n`,
              `packages/workspace-b\n`,
              `packages/workspace-c\n`,
              `packages/workspace-c/packages/workspace-d\n`,
              `packages/workspace-c/packages/workspace-d/packages/workspace-e\n`,
              `packages/workspace-c/packages/workspace-f\n`,
              `packages/workspace-c/packages/workspace-g\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should handle global scripts getting downgraded to a normal script`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
          scripts: {
            [`g:echo`]: `echo root workspace`,
          },
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `--topological`, `run`, `g:echo`)).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `root workspace\n`,
              `Test Workspace G\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should include dependencies if using --recursive`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--recursive`, `--topological`, `run`, `print`, {cwd: `${path}/packages/workspace-b`})).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `Test Workspace A\n`,
              `Test Workspace C\n`,
              `Test Workspace B\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `should include dependencies of workspaces matching the from filter if using --from and --recursive`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await setupWorkspaces(path);
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--recursive`, `--topological`, `--from`, `{workspace-a,workspace-b,workspace-g}`, `run`, `print`, {cwd: path})).resolves.toEqual({
            code: 0,
            stderr: ``,
            stdout: [
              `Test Workspace A\n`,
              `Test Workspace C\n`,
              `Test Workspace B\n`,
              `Test Workspace G\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );

    test(
      `--since runs on no workspaces if there have been no changes`,
      makeWorkspacesForeachSinceEnv(async ({run}) => {
        await expect(run(`workspaces`, `foreach`, `--since`, `run`, `print`)).resolves.toEqual({
          code: 0,
          stderr: ``,
          stdout: [
            ...forEachVerboseDone,
          ].join(``),
        });
      }),
    );

    test(
      `--since runs only on changed workspaces`,
      makeWorkspacesForeachSinceEnv(async ({path, run}) => {
        await writeJson(`${path}/packages/workspace-a/delta.json`, {});

        await expect(run(`workspaces`, `foreach`, `--since`, `run`, `print`)).resolves.toEqual({
          code: 0,
          stderr: ``,
          stdout: [
            `Test Workspace A\n`,
            ...forEachVerboseDone,
          ].join(``),
        });
      }),
    );

    test(
      `--since runs on no workspaces if there are no staged or unstaged changes on the default branch`,
      makeWorkspacesForeachSinceEnv(async ({git, path, run}) => {
        await writeJson(`${path}/packages/workspace-a/delta.json`, {});

        await git(`add`, `.`);
        await git(`commit`, `-m`, `wip`);

        await expect(run(`workspaces`, `foreach`, `--since`, `run`, `print`)).resolves.toEqual({
          code: 0,
          stderr: ``,
          stdout: [
            ...forEachVerboseDone,
          ].join(``),
        });
      }),
    );

    test(
      `--since runs on workspaces changed since commit`,
      makeWorkspacesForeachSinceEnv(async ({git, path, run}) => {
        await writeJson(`${path}/packages/workspace-a/delta.json`, {});

        await git(`add`, `.`);
        await git(`commit`, `-m`, `wip`);

        const ref = (await git(`rev-parse`, `HEAD`)).stdout.trim();

        await writeJson(`${path}/packages/workspace-b/delta.json`, {});
        await writeJson(`${path}/packages/workspace-c/delta.json`, {});

        await expect(run(`workspaces`, `foreach`, `--since=${ref}`, `run`, `print`)).resolves.toEqual({
          code: 0,
          stderr: ``,
          stdout: [
            `Test Workspace B\n`,
            `Test Workspace C\n`,
            ...forEachVerboseDone,
          ].join(``),
        });
      }),
    );

    test(
      `--since runs on workspaces changed since branching from the default branch`,
      makeWorkspacesForeachSinceEnv(async ({git, path, run}) => {
        await writeJson(`${path}/packages/workspace-a/delta.json`, {});

        await git(`add`, `.`);
        await git(`commit`, `-m`, `wip`);
        await git(`checkout`, `-b`, `feature`);

        await writeJson(`${path}/packages/workspace-b/delta.json`, {});
        await writeJson(`${path}/packages/workspace-c/delta.json`, {});

        await expect(run(`workspaces`, `foreach`, `--since`, `run`, `print`)).resolves.toEqual({
          code: 0,
          stderr: ``,
          stdout: [
            `Test Workspace B\n`,
            `Test Workspace C\n`,
            ...forEachVerboseDone,
          ].join(``),
        });
      }),
    );

    test(
      `--since --recursive runs on workspaces changed and their dependents`,
      makeWorkspacesForeachSinceEnv(async ({git, path, run}) => {
        await writeJson(`${path}/packages/workspace-a/delta.json`, {});

        await expect(run(`workspaces`, `foreach`, `--since`, `--recursive`, `run`, `print`)).resolves.toEqual({
          code: 0,
          stderr: ``,
          stdout: [
            `Test Workspace A\n`,
            `Test Workspace B\n`,
            `Test Workspace C\n`,
            `Test Workspace D\n`,
            `Test Workspace E\n`,
            `Test Workspace F\n`,
            ...forEachVerboseDone,
          ].join(``),
        });
      }),
    );

    test(
      `--since only runs on workspaces whose recursive dependency trees changed when the lockfile changes`,
      makeTemporaryEnv({
        private: true,
        workspaces: [`packages/*`],
      }, async ({path, run}) => {
        // Create two workspaces: workspace-a depends on one-range-dep (which depends on no-deps)
        // and workspace-b has no npm dependencies
        await writeJson(`${path}/packages/workspace-a/package.json`, {
          name: `workspace-a`,
          version: `1.0.0`,
          scripts: {
            print: `echo Test Workspace A`,
          },
          dependencies: {
            [`one-range-dep`]: `1.0.0`,
          },
        });

        await writeJson(`${path}/packages/workspace-b/package.json`, {
          name: `workspace-b`,
          version: `1.0.0`,
          scripts: {
            print: `echo Test Workspace B`,
          },
        });

        const git = (...args) => execFile(`git`, args, {cwd: path});

        // Install with only no-deps@1.0.0 visible, so one-range-dep resolves to no-deps@1.0.0
        await setPackageWhitelist(new Map([[`no-deps`, new Set([`1.0.0`])]]), async () => {
          await run(`install`);
        });

        await git(`init`, `.`);
        await git(`config`, `user.name`, `John Doe`);
        await git(`config`, `user.email`, `john.doe@example.org`);
        await git(`config`, `commit.gpgSign`, `false`);
        await git(`add`, `.`);
        await git(`commit`, `-m`, `First commit`);

        // Now make no-deps@1.1.0 visible and upgrade no-deps
        await setPackageWhitelist(new Map([[`no-deps`, new Set([`1.0.0`, `1.1.0`])]]), async () => {
          await run(`up`, `-R`, `no-deps`);
        });

        // The lockfile changed, but only workspace-a's dependency tree changed (via one-range-dep -> no-deps)
        // workspace-b should not be included since it doesn't depend on no-deps
        await expect(run(`workspaces`, `foreach`, `--since`, `run`, `print`)).resolves.toEqual({
          code: 0,
          stderr: ``,
          stdout: [
            `Test Workspace A\n`,
            ...forEachVerboseDone,
          ].join(``),
        });
      }),
    );

    test(
      `it should run on workspaces with matching binaries`,
      makeTemporaryEnv(
        {
          dependencies: {
            'has-bin-entries': `1.0.0`,
          },
        },
        async ({run}) => {
          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `run`, `has-bin-entries`, `binary-executed`)).resolves.toMatchObject({
            code: 0,
            stdout: expect.stringContaining(`binary-executed`),
          });
        },
      ),
    );

    for (const [mode, flags] of [[`buffered`, []], [`interlaced`, [`--parallel`, `--interlaced`]]]) {
      test(
        `should forward what the commands write to stderr (${mode})`,
        makeTemporaryEnv(
          {
            private: true,
            workspaces: [`packages/*`],
          },
          async ({path, run}) => {
            await writeFile(`${path}/packages/workspace-a/fail.js`, getOutputContent());
            await writeJson(`${path}/packages/workspace-a/package.json`, {
              name: `workspace-a`,
              version: `1.0.0`,
              scripts: {
                fail: `node fail.js`,
              },
            });

            await run(`install`);

            await expect(run(`workspaces`, `foreach`, `--all`, `-vv`, ...flags, `run`, `fail`)).rejects.toMatchObject({
              code: 1,
              stdout: [
                `[workspace-a]: Process started\n`,
                `[workspace-a]: stdout 1\n`,
                `[workspace-a]: stderr 1\n`,
                `[workspace-a]: stderr 2\n`,
                `[workspace-a]: stdout 2\n`,
                `[workspace-a]: stderr 3\n`,
                `[workspace-a]: Process exited (exit code 3)\n`,
                ...forEachVerboseDone,
              ].join(``),
            });
          },
        ),
      );
    }

    test(
      `should forward what the commands write to stderr without prefix by default`,
      makeTemporaryEnv(
        {
          private: true,
          workspaces: [`packages/*`],
        },
        async ({path, run}) => {
          await writeJson(`${path}/packages/workspace-a/package.json`, {
            name: `workspace-a`,
            version: `1.0.0`,
            scripts: {
              fail: `node -e "console.error('the reason'); process.exitCode = 3"`,
            },
          });

          await run(`install`);

          await expect(run(`workspaces`, `foreach`, `--all`, `run`, `fail`)).rejects.toMatchObject({
            code: 1,
            stdout: [
              `the reason\n`,
              ...forEachVerboseDone,
            ].join(``),
          });
        },
      ),
    );
  });
});

function getClientContent(mutex, name) {
  return `
    const fs = require('fs');
    const path = require('path');

    const mutex = ${JSON.stringify(mutex)};
    const mutexDir = path.dirname(mutex);

    async function handshake() {
      fs.unlinkSync(mutex);

      while (fs.readdirSync(mutexDir).length !== 0) {
        await sleep();
      }
    }

    async function sleep() {
      await new Promise(resolve => {
        setTimeout(resolve, 16);
      });
    }

    async function main() {
      await handshake();

      for (let t = 0; t < 60; ++t) {
        process.stdout.write(${JSON.stringify(name)} + '\\n');
        await sleep();
      }
    }

    main();
  `;
}

// Writes to both streams, leaving enough time between a write to one and
// the next write to the other for the order to be observable from outside.
function getOutputContent() {
  return `
    const sleep = () => new Promise(resolve => {
      setTimeout(resolve, 250);
    });

    async function main() {
      process.stdout.write('stdout 1\\n');
      await sleep();
      process.stderr.write('stderr 1\\nstderr 2\\n');
      await sleep();
      process.stdout.write('stdout 2\\n');
      await sleep();
      process.stderr.write('stderr 3\\n');

      process.exitCode = 3;
    }

    main();
  `;
}

function makeWorkspacesForeachSinceEnv(cb) {
  return makeTemporaryEnv({
    private: true,
    workspaces: [`packages/*`],
  }, async ({path, run, ...rest}) => {
    await setupWorkspaces(path);

    const git = (...args) => execFile(`git`, args, {cwd: path});

    await run(`install`);

    await git(`init`, `.`);

    // Otherwise we can't always commit
    await git(`config`, `user.name`, `John Doe`);
    await git(`config`, `user.email`, `john.doe@example.org`);
    await git(`config`, `commit.gpgSign`, `false`);

    await git(`add`, `.`);
    await git(`commit`, `-m`, `First commit`);

    await cb({path, run, ...rest, git});
  });
}
