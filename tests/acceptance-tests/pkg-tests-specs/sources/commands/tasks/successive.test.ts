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

const writeTaskfile = async (path: PortablePath, rel: string, lines: Array<string>) => {
  await xfs.writeFilePromise(ppath.join(path, rel as PortablePath), lines.join(`\n`));
};

const readLog = async (path: PortablePath) => {
  const content = await xfs.readFilePromise(ppath.join(path, `log` as PortablePath), `utf8`).catch(() => ``);
  return content.split(`\n`).filter(Boolean);
};

async function waitUntil(predicate: () => Promise<boolean>, timeout = 10000) {
  const deadline = Date.now() + timeout;

  while (!await predicate() && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 100));
  }
}

const env = {YARN_TASK_CONCURRENCY: `4`};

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
      runSwitch(`tasks`, `run`, `--no-standalone`, `--json`, ...args, {env, ...opts}).catch((e: any) => e),
      timeout,
    ]);

    const events = result.stdout.trim().split(`\n`).filter(Boolean).map((line: string) => JSON.parse(line));
    const indexOf = (type: string, taskId: string) => events.findIndex((e: any) => e.type === type && e.taskId === taskId);

    return {
      code: result.code ?? 0,
      started: events.filter((e: any) => e.type === `task-started`).map((e: any) => e.taskId),
      startOf: (taskId: string) => indexOf(`task-started`, taskId),
      endOf: (taskId: string) => indexOf(`task-completed`, taskId),
    };
  } finally {
    clearTimeout(timer);
  }
}

describe(`Commands`, () => {
  describe(`tasks run (successive runs through the same daemon)`, () => {
    test(
      `it should wait for a dependency added to a task since the previous run`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        const tasks = [
          `lint:`,
          `  echo lint`,
          ``,
          `typecheck:`,
          `  sleep 0.5`,
          `  echo typecheck`,
          ``,
        ];

        await writeTaskfile(path, `taskfile`, [...tasks, `build: lint`, `  echo build`]);
        await run(`install`);

        const first = await runTasks(runSwitch, [`build`]);
        expect(first.code).toEqual(0);
        expect(first.started).toEqual([`test-package:lint`, `test-package:build`]);

        await writeTaskfile(path, `taskfile`, [...tasks, `build: lint typecheck`, `  echo build`]);

        const second = await runTasks(runSwitch, [`build`]);
        expect(second.code).toEqual(0);
        expect(second.started).toEqual([`test-package:lint`, `test-package:typecheck`, `test-package:build`]);
        expect(second.endOf(`test-package:typecheck`)).toBeLessThan(second.startOf(`test-package:build`));
      })),
    );

    test(
      `it should stop waiting for a dependency removed from a task since the previous run`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        const tasks = [
          `lint:`,
          `  echo lint`,
          ``,
          `typecheck:`,
          `  echo typecheck`,
          ``,
        ];

        await writeTaskfile(path, `taskfile`, [...tasks, `build: lint typecheck`, `  echo build`]);
        await run(`install`);

        const first = await runTasks(runSwitch, [`build`]);
        expect(first.code).toEqual(0);

        await writeTaskfile(path, `taskfile`, [...tasks, `build: lint`, `  echo build`]);

        const second = await runTasks(runSwitch, [`build`]);
        expect(second.code).toEqual(0);
        expect(second.started).toEqual([`test-package:lint`, `test-package:build`]);
      })),
    );

    test(
      `it should follow the "&" markers added to and removed from a dependency list since the previous run`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        const tasks = [
          `lint:`,
          `  sleep 0.5`,
          ``,
          `typecheck:`,
          `  sleep 0.5`,
          ``,
        ];

        const sequential = [...tasks, `build: lint typecheck`, `  echo build`];
        const parallel = [...tasks, `build: lint& typecheck&`, `  echo build`];

        await writeTaskfile(path, `taskfile`, sequential);
        await run(`install`);

        const first = await runTasks(runSwitch, [`build`]);
        expect(first.code).toEqual(0);
        expect(first.endOf(`test-package:lint`)).toBeLessThan(first.startOf(`test-package:typecheck`));

        await writeTaskfile(path, `taskfile`, parallel);

        const second = await runTasks(runSwitch, [`build`]);
        expect(second.code).toEqual(0);
        expect(second.startOf(`test-package:typecheck`)).toBeLessThan(second.endOf(`test-package:lint`));
        expect(second.startOf(`test-package:lint`)).toBeLessThan(second.endOf(`test-package:typecheck`));

        await writeTaskfile(path, `taskfile`, sequential);

        const third = await runTasks(runSwitch, [`build`]);
        expect(third.code).toEqual(0);
        expect(third.endOf(`test-package:lint`)).toBeLessThan(third.startOf(`test-package:typecheck`));
      })),
    );

    test(
      `it should run a task alone after a run that ordered it after one of its siblings`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        await writeTaskfile(path, `taskfile`, [
          `a:`,
          `  echo a`,
          ``,
          `b:`,
          `  echo b`,
          ``,
          `x: a b`,
          `  echo x`,
        ]);

        await run(`install`);

        const first = await runTasks(runSwitch, [`x`]);
        expect(first.code).toEqual(0);
        expect(first.started).toEqual([`test-package:a`, `test-package:b`, `test-package:x`]);

        // "b after a" only holds within a run of `x`
        const second = await runTasks(runSwitch, [`b`]);
        expect(second.code).toEqual(0);
        expect(second.started).toEqual([`test-package:b`]);
      })),
    );

    test(
      `it should run the task of a dependency alone after a run that ordered it after a task of its dependent`,
      makeTemporaryMonorepoEnv({
        name: `root`,
        workspaces: [`packages/*`],
      }, {
        [`packages/lib`]: {name: `lib`},
        [`packages/app`]: {name: `app`, dependencies: {[`lib`]: `workspace:*`}},
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        await writeTaskfile(path, `packages/lib/taskfile`, [
          `build:`,
          `  echo build-lib`,
        ]);

        await writeTaskfile(path, `packages/app/taskfile`, [
          `lint:`,
          `  echo lint-app`,
          ``,
          `build: lint *:build&`,
          `  echo build-app`,
        ]);

        await run(`install`);

        const first = await runTasks(runSwitch, [`build`], {cwd: ppath.join(path, `packages/app` as PortablePath)});
        expect(first.code).toEqual(0);
        expect(first.started).toEqual([`app:lint`, `lib:build`, `app:build`]);

        const second = await runTasks(runSwitch, [`build`], {cwd: ppath.join(path, `packages/lib` as PortablePath)});
        expect(second.code).toEqual(0);
        expect(second.started).toEqual([`lib:build`]);
      })),
    );

    test(
      `it should run a task added to the taskfile since the previous run`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        await writeTaskfile(path, `taskfile`, [
          `first:`,
          `  echo first`,
        ]);

        await run(`install`);

        expect(await runTasks(runSwitch, [`first`])).toMatchObject({code: 0, started: [`test-package:first`]});

        await writeTaskfile(path, `taskfile`, [
          `first:`,
          `  echo first`,
          ``,
          `second: first`,
          `  echo second`,
        ]);

        expect(await runTasks(runSwitch, [`second`])).toMatchObject({code: 0, started: [`test-package:first`, `test-package:second`]});
      })),
    );

    test(
      `it should run a task added to a taskfile that didn't exist when the daemon started`,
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
          `  echo first`,
        ]);

        expect(await runTasks(runSwitch, [`first`])).toMatchObject({code: 0, started: [`root:first`]});

        await writeTaskfile(path, `taskfile`, [
          `first:`,
          `  echo first`,
          ``,
          `second:`,
          `  echo second`,
        ]);

        expect(await runTasks(runSwitch, [`second`])).toMatchObject({code: 0, started: [`root:second`]});
      })),
    );

    test(
      `it should restart a persistent task with the definitions and dependencies of the current taskfile`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        await writeTaskfile(path, `taskfile`, [
          `build:`,
          `  echo build-v1 >> log`,
          ``,
          `@persistent`,
          `dev: build`,
          `  echo dev-v1 >> log`,
          `  sleep 60`,
        ]);

        await run(`install`);

        let hasFirstRunEnded = false;
        runSwitch(`tasks`, `run`, `--no-standalone`, `dev`, {env}).catch(() => {}).then(() => {
          hasFirstRunEnded = true;
        });

        await waitUntil(async () => (await readLog(path)).includes(`dev-v1`));

        // The run ends once the daemon has seen the stopped process exit
        await runSwitch(`tasks`, `stop`, `dev`);
        await waitUntil(async () => hasFirstRunEnded);

        await writeTaskfile(path, `taskfile`, [
          `build:`,
          `  echo build-v2 >> log`,
          ``,
          `lint:`,
          `  sleep 0.3`,
          `  echo lint-v2 >> log`,
          ``,
          `@persistent`,
          `dev: lint build`,
          `  echo dev-v2 >> log`,
          `  sleep 60`,
        ]);

        runSwitch(`tasks`, `run`, `--no-standalone`, `dev`, {env}).catch(() => {});
        await waitUntil(async () => (await readLog(path)).length >= 5);

        expect(await readLog(path)).toEqual([`build-v1`, `dev-v1`, `lint-v2`, `build-v2`, `dev-v2`]);

        await runSwitch(`tasks`, `stop`, `dev`).catch(() => {});
      })),
    );
  });
});
