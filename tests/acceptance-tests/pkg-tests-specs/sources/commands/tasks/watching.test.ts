import {ppath, xfs, PortablePath} from '@yarnpkg/fslib';

import {RunFunction}              from '../../../../pkg-tests-core/sources/utils/tests';

function cleanupDaemon(cb: RunFunction): RunFunction {
  return async args => {
    try {
      await cb(args);
    } finally {
      await args.runSwitch(`switch`, `daemon`, `--kill-all`);
    }
  };
}

/**
 * Runs read the taskfiles from disk, but the daemon follows them on its own
 * as well, asynchronously; give it the time to notice a change when what is
 * checked is that the change left something alone.
 */
const letDaemonNotice = () => new Promise(resolve => setTimeout(resolve, 200));

const writeTaskfile = async (path: PortablePath, rel: string, lines: Array<string>) => {
  await xfs.writeFilePromise(ppath.join(path, rel as PortablePath), lines.join(`\n`));
};

/**
 * Replace the taskfile by renaming a new file over it, like the editors that
 * save atomically.
 */
const replaceTaskfile = async (path: PortablePath, rel: string, lines: Array<string>) => {
  const target = ppath.join(path, rel as PortablePath);
  const temporary = `${target}.tmp` as PortablePath;

  await xfs.writeFilePromise(temporary, lines.join(`\n`));

  // Windows refuses to replace a file while a program has it open, which the
  // daemon does for a short time each time it notices a change
  const deadline = Date.now() + 10000;

  while (true) {
    try {
      await xfs.renamePromise(temporary, target);
      return;
    } catch (error: any) {
      if (error.code !== `EPERM` || Date.now() > deadline)
        throw error;

      await new Promise(resolve => setTimeout(resolve, 50));
    }
  }
};

async function waitUntil(predicate: () => Promise<boolean>, timeout = 10000) {
  const deadline = Date.now() + timeout;

  while (!await predicate() && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
}

const env = {YARN_TASK_CONCURRENCY: `4`};

// Windows knows nothing about the pids Git Bash gives to its processes
const ECHO_PID = process.platform === `win32`
  ? `cat /proc/$$/winpid`
  : `echo $$`;

/**
 * The shell creates the file of a redirection before the command writing into
 * it runs, and `cat` takes a while to start on Windows; the pid is written
 * under another name and moved in place, so that the file is complete as soon
 * as it exists.
 */
const writePid = (file: string) => `${ECHO_PID} > ${file}.tmp && mv ${file}.tmp ${file}`;

/**
 * Run tasks through the background daemon, which outlives the command. A run
 * that never completes is reported as an error rather than left to time the
 * test out, so that the daemon (and the stuck run with it) gets stopped.
 */
async function runTasks(runSwitch: any, args: Array<string>, opts: Record<string, any> = {}) {
  let timer: NodeJS.Timeout | undefined;

  const timeout = new Promise<never>((resolve, reject) => {
    timer = setTimeout(() => reject(new Error(`The run didn't complete: tasks run ${args.join(` `)}`)), 15000);
  });

  try {
    const result: any = await Promise.race([
      runSwitch(`tasks`, `run`, `--no-standalone`, ...args, {env, ...opts}).catch((e: any) => e),
      timeout,
    ]);

    return {code: result.code ?? 0, stdout: result.stdout as string};
  } finally {
    clearTimeout(timer);
  }
}

describe(`Commands`, () => {
  describe(`tasks run (taskfiles changing while the daemon runs)`, () => {
    test(
      `it should follow a root taskfile created after the daemon started`,
      makeTemporaryMonorepoEnv({
        name: `root`,
        workspaces: [`packages/*`],
      }, {
        [`packages/lib`]: {name: `lib`},
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        await run(`install`);

        await runSwitch(`switch`, `daemon`, `--open`, {env});

        await writeTaskfile(path, `taskfile`, [
          `first:`,
          `  echo first-done`,
        ]);

        expect(await runTasks(runSwitch, [`first`])).toEqual({code: 0, stdout: `first-done\n`});

        await writeTaskfile(path, `taskfile`, [
          `first:`,
          `  echo first-done`,
          ``,
          `second:`,
          `  echo second-done`,
        ]);

        expect(await runTasks(runSwitch, [`second`])).toEqual({code: 0, stdout: `second-done\n`});
      })),
    );

    test(
      `it should follow a workspace taskfile created after the workspace ran a default task`,
      makeTemporaryMonorepoEnv({
        name: `root`,
        workspaces: [`packages/*`],
      }, {
        [`packages/lib`]: {name: `lib`},
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        const cwd = ppath.join(path, `packages/lib` as PortablePath);

        await writeTaskfile(path, `taskfile`, [
          `@defaultTask`,
          `build:`,
          `  echo default-build`,
        ]);

        await run(`install`);

        expect(await runTasks(runSwitch, [`build`], {cwd})).toEqual({code: 0, stdout: `default-build\n`});

        await writeTaskfile(path, `packages/lib/taskfile`, [
          `build:`,
          `  echo local-build`,
          ``,
          `check: build`,
          `  echo check-done`,
        ]);

        expect(await runTasks(runSwitch, [`check`], {cwd})).toEqual({code: 0, stdout: `local-build\ncheck-done\n`});
      })),
    );

    test(
      `it should keep following a taskfile that gets replaced rather than rewritten`,
      makeTemporaryMonorepoEnv({
        name: `root`,
        workspaces: [`packages/*`],
      }, {
        [`packages/lib`]: {name: `lib`},
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        const tasks = [
          `first:`,
          `  echo first-done`,
        ];

        await writeTaskfile(path, `taskfile`, tasks);
        await run(`install`);

        expect(await runTasks(runSwitch, [`first`])).toEqual({code: 0, stdout: `first-done\n`});

        // The first replacement removes the file the daemon knew; the runs
        // that follow see the second one all the same
        tasks.push(``, `second:`, `  echo second-done`);
        await replaceTaskfile(path, `taskfile`, tasks);

        tasks.push(``, `third:`, `  echo third-done`);
        await replaceTaskfile(path, `taskfile`, tasks);

        expect(await runTasks(runSwitch, [`third`])).toEqual({code: 0, stdout: `third-done\n`});
        expect(await runTasks(runSwitch, [`second`])).toEqual({code: 0, stdout: `second-done\n`});
      })),
    );

    test(
      `it should leave a running task alone when its taskfile is rewritten`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        const tasks = [
          `slow:`,
          `  touch started`,
          `  sleep 2`,
          `  echo slow-done`,
        ];

        await writeTaskfile(path, `taskfile`, tasks);
        await run(`install`);

        const slow = runTasks(runSwitch, [`slow`]);
        await waitUntil(() => xfs.existsPromise(ppath.join(path, `started` as PortablePath)));

        // Each rewrite truncates the file before filling it again; the
        // daemon may read it at any point in between
        for (let t = 0; t < 50; ++t)
          await xfs.writeFilePromise(ppath.join(path, `taskfile` as PortablePath), tasks.join(`\n`));

        expect(await slow).toEqual({code: 0, stdout: `slow-done\n`});
      })),
    );

    test(
      `it should let a run finish with the tasks it scheduled when they are removed from the taskfile`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        await writeTaskfile(path, `taskfile`, [
          `first:`,
          `  touch started`,
          `  sleep 1`,
          `  echo first-done`,
          ``,
          `second: first`,
          `  echo second-done`,
        ]);

        await run(`install`);

        const second = runTasks(runSwitch, [`second`]);
        await waitUntil(() => xfs.existsPromise(ppath.join(path, `started` as PortablePath)));

        await writeTaskfile(path, `taskfile`, [
          `other:`,
          `  echo other-done`,
        ]);

        expect(await second).toEqual({code: 0, stdout: `first-done\nsecond-done\n`});

        // The removal applies to the runs that follow
        expect(await runTasks(runSwitch, [`second`])).toMatchObject({code: 1});
        expect(await runTasks(runSwitch, [`other`])).toEqual({code: 0, stdout: `other-done\n`});
      })),
    );

    test(
      `it should keep a persistent task running, listed and stoppable when it is removed from the taskfile`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        await writeTaskfile(path, `taskfile`, [
          `@persistent`,
          `dev:`,
          `  ${writePid(`dev.pid`)}`,
          `  sleep 60`,
        ]);

        await run(`install`);

        runSwitch(`tasks`, `run`, `--no-standalone`, `dev`, {env}).catch(() => {});
        await waitUntil(() => xfs.existsPromise(ppath.join(path, `dev.pid` as PortablePath)));

        const pid = parseInt(await xfs.readFilePromise(ppath.join(path, `dev.pid` as PortablePath), `utf8`), 10);

        await writeTaskfile(path, `taskfile`, [
          `other:`,
          `  echo other-done`,
        ]);

        await letDaemonNotice();

        expect(() => process.kill(pid, 0)).not.toThrow();

        const {stdout} = await runSwitch(`tasks`, `--json`);
        expect(stdout.trim().split(`\n`).filter(Boolean).map((line: string) => JSON.parse(line))).toMatchObject([
          {workspace: `test-package`, taskName: `dev`},
        ]);

        await expect(runSwitch(`tasks`, `stop`, `dev`)).resolves.toMatchObject({
          stdout: expect.stringContaining(`stopped successfully`),
        });

        await waitUntil(async () => {
          try {
            process.kill(pid, 0);
            return false;
          } catch {
            return true;
          }
        });

        expect(() => process.kill(pid, 0)).toThrow();
      })),
    );
  });
});
