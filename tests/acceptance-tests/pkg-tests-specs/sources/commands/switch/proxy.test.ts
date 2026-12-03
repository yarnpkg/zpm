import {npath, ppath, xfs}             from '@yarnpkg/fslib';
import {spawn}                         from 'child_process';
import {delimiter}                     from 'path';

import {interrupt, spawnInterruptible} from '../../../../pkg-tests-core/sources/utils/exec';
import {RunFunction, testIf}           from '../../../../pkg-tests-core/sources/utils/tests';

function cleanupDaemon(cb: RunFunction): RunFunction {
  return async args => {
    try {
      await cb(args);
    } finally {
      await args.runSwitch(`switch`, `daemon`, `--kill-all`);
    }
  };
}

const getSwitchBinaryPath = () =>
  process.env.TEST_SWITCH_BINARY
    ?? require.resolve(`${__dirname}/../../../../../../target/release/yarn${process.platform === `win32` ? `.exe` : ``}`);

const getYarnBinBinaryPath = () =>
  process.env.TEST_BINARY
    ?? require.resolve(`${__dirname}/../../../../../../target/release/yarn-bin${process.platform === `win32` ? `.exe` : ``}`);

describe(`Commands`, () => {
  describe(`switch proxy`, () => {
    test(
      `it should exit with code 0 when a persistent task receives SIGINT`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch, yarnBinary}) => {
        await xfs.writeFilePromise(ppath.join(path, `taskfile`), [
          `@persistent`,
          `server:`,
          `  echo "server-started"`,
          `  sleep 60`,
        ].join(`\n`));

        await run(`install`);

        // Only a shared daemon lets the persistent task be detached from; on
        // CI, `tasks run` would otherwise default to a standalone daemon
        const daemon = await runSwitch(`switch`, `daemon`, `--open`);

        // Spawn the persistent task
        const child = spawnInterruptible(yarnBinary, [`tasks`, `run`, `server`], {
          cwd: npath.fromPortablePath(path),
          env: {...process.env, [`YARN_DAEMON_SERVER`]: daemon.stdout.trim()},
          stdio: [`ignore`, `pipe`, `pipe`],
        });

        // Wait for the task to start
        await new Promise<void>((resolve, reject) => {
          const timeout = setTimeout(() => {
            reject(new Error(`Timeout waiting for server to start`));
          }, 10000);

          child.stdout?.on(`data`, (data: Buffer) => {
            if (data.toString().includes(`server-started`)) {
              clearTimeout(timeout);
              resolve();
            }
          });

          child.on(`error`, err => {
            clearTimeout(timeout);
            reject(err);
          });
        });

        // The process may exit before `interrupt` returns
        const closed = new Promise<number | null>(resolve => {
          child.on(`close`, code => {
            resolve(code);
          });
        });

        // Send SIGINT to the child process
        await interrupt(child);

        // The process should exit with code 0, not 130 (SIGINT)
        expect(await closed).toBe(0);

        // It detached from the task rather than stopping it
        await runSwitch(`tasks`, `stop`, `server`);
      })),
    );

    test(
      `it should delegate SIGINT to child when sent to the process group`,
      makeTemporaryEnv({
        name: `test-package`,
      }, async ({path, run}) => {
        await xfs.writeFilePromise(ppath.join(path, `signal-test.js`), [
          `process.on("SIGINT", () => {`,
          `  process.stdout.write("SIGINT handled\\n");`,
          `  process.exit(0);`,
          `});`,
          `process.stdout.write("ready\\n");`,
          `setInterval(() => {}, 1000);`,
        ].join(`\n`));

        await run(`install`);

        const nativePath = npath.fromPortablePath(path);
        const switchBinary = getSwitchBinaryPath();
        const yarnBinBinary = getYarnBinBinaryPath();

        const child = spawnInterruptible(switchBinary, [`node`, `signal-test.js`], {
          cwd: nativePath,
          detached: true,
          stdio: [`ignore`, `pipe`, `pipe`],
          env: {
            HOME: npath.dirname(nativePath),
            PATH: `${nativePath}/bin${delimiter}${process.env.PATH}`,
            YARN_IS_TEST_ENV: `true`,
            YARN_GLOBAL_FOLDER: `${nativePath}/.yarn/global`,
            YARN_ENABLE_TELEMETRY: `0`,
            YARN_ENABLE_PROGRESS_BARS: `false`,
            YARN_ENABLE_TIMERS: `false`,
            FORCE_COLOR: `0`,
            NODE_OPTIONS: ``,
            YARNSW_DEFAULT: `local:${yarnBinBinary}`,
          },
        });

        await new Promise<void>((resolve, reject) => {
          const timeout = setTimeout(() => {
            reject(new Error(`Timeout waiting for child to be ready`));
          }, 10000);

          child.stdout?.on(`data`, (data: Buffer) => {
            if (data.toString().includes(`ready`)) {
              clearTimeout(timeout);
              resolve();
            }
          });

          child.on(`error`, err => {
            clearTimeout(timeout);
            reject(err);
          });
        });

        // The process may exit before `interrupt` returns
        const closed = new Promise<number | null>(resolve => {
          child.on(`close`, code => resolve(code));
        });

        // Send SIGINT to the entire process group (simulates Ctrl-C)
        await interrupt(child, {group: true});

        expect(await closed).toBe(0);
      }),
    );

    testIf(
      `sigterm`,
      `it should delegate SIGTERM to child when sent to the process group`,
      makeTemporaryEnv({
        name: `test-package`,
      }, async ({path, run}) => {
        await xfs.writeFilePromise(ppath.join(path, `signal-test.js`), [
          `process.on("SIGTERM", () => {`,
          `  process.stdout.write("SIGTERM handled\\n");`,
          `  process.exit(0);`,
          `});`,
          `process.stdout.write("ready\\n");`,
          `setInterval(() => {}, 1000);`,
        ].join(`\n`));

        await run(`install`);

        const nativePath = npath.fromPortablePath(path);
        const switchBinary = getSwitchBinaryPath();
        const yarnBinBinary = getYarnBinBinaryPath();

        const child = spawn(switchBinary, [`node`, `signal-test.js`], {
          cwd: nativePath,
          detached: true,
          stdio: [`ignore`, `pipe`, `pipe`],
          env: {
            HOME: npath.dirname(nativePath),
            PATH: `${nativePath}/bin${delimiter}${process.env.PATH}`,
            YARN_IS_TEST_ENV: `true`,
            YARN_GLOBAL_FOLDER: `${nativePath}/.yarn/global`,
            YARN_ENABLE_TELEMETRY: `0`,
            YARN_ENABLE_PROGRESS_BARS: `false`,
            YARN_ENABLE_TIMERS: `false`,
            FORCE_COLOR: `0`,
            NODE_OPTIONS: ``,
            YARNSW_DEFAULT: `local:${yarnBinBinary}`,
          },
        });

        await new Promise<void>((resolve, reject) => {
          const timeout = setTimeout(() => {
            reject(new Error(`Timeout waiting for child to be ready`));
          }, 10000);

          child.stdout?.on(`data`, (data: Buffer) => {
            if (data.toString().includes(`ready`)) {
              clearTimeout(timeout);
              resolve();
            }
          });

          child.on(`error`, err => {
            clearTimeout(timeout);
            reject(err);
          });
        });

        // Send SIGTERM to the entire process group (simulates docker stop / tini)
        process.kill(-child.pid!, `SIGTERM`);

        const exitCode = await new Promise<number | null>(resolve => {
          child.on(`close`, code => resolve(code));
        });

        expect(exitCode).toBe(0);
      }),
    );
  });
});
