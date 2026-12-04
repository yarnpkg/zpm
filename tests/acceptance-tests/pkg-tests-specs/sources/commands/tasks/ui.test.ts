import {ppath, xfs}  from '@yarnpkg/fslib';

import {RunFunction} from '../../../../pkg-tests-core/sources/utils/tests';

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
 * Poll until the predicate holds or the deadline expires. It doesn't throw on
 * timeout: the assertions that follow report what went wrong.
 */
async function waitUntil(predicate: () => boolean | Promise<boolean>, timeout = 10000) {
  const deadline = Date.now() + timeout;

  while (!await predicate() && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
}

/**
 * A client of the daemon speaking its protocol directly, like the web panel
 * and the terminal interface do.
 */
async function connectToDaemon(url: string) {
  const socket = new WebSocket(url);
  const messages: Array<any> = [];

  socket.addEventListener(`message`, event => {
    messages.push(JSON.parse(String(event.data)));
  });

  await new Promise((resolve, reject) => {
    socket.addEventListener(`open`, resolve);
    socket.addEventListener(`error`, reject);
  });

  let nextRequestId = 1;

  return {
    async request(request: Record<string, unknown>) {
      const requestId = nextRequestId++;
      socket.send(JSON.stringify({requestId, request}));

      const isResponse = (message: any) => message.kind === `response` && message.requestId === requestId;
      await waitUntil(() => messages.some(isResponse));

      return messages.find(isResponse)?.response;
    },

    notifications() {
      return messages.filter(message => message.kind === `notification`).map(message => message.notification);
    },

    close() {
      socket.close();
    },
  };
}

describe(`Commands`, () => {
  describe(`tasks ui`, () => {
    test(
      `it should require an interactive terminal`,
      makeTemporaryEnv({
        name: `test-package`,
      }, async ({run}) => {
        await expect(run(`tasks`, `ui`)).rejects.toMatchObject({
          code: 1,
          stdout: expect.stringContaining(`The task interface requires an interactive terminal`),
        });
      }),
    );

    test(
      `it should let the interfaces watch the tasks pushed by other clients, with their output`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        await xfs.writeFilePromise(ppath.join(path, `taskfile`), [
          `build:`,
          `  echo "line 1"`,
          `  echo "line 2"`,
        ].join(`\n`));

        await run(`install`);

        const {stdout} = await runSwitch(`switch`, `daemon`, `--open`);
        const client = await connectToDaemon(stdout.trim().split(`\n`)[0]!);

        try {
          await expect(client.request({type: `watchTasks`, output: true})).resolves.toEqual({type: `tasksWatched`});

          // Pushed by another client: the command
          await runSwitch(`tasks`, `run`, `build`);

          await waitUntil(() => client.notifications().some(notification => notification.type === `taskCompleted`));

          const notifications = client.notifications();

          expect(notifications.find(notification => notification.type === `taskStarted`)).toEqual({
            type: `taskStarted`,
            taskId: expect.stringMatching(/^test-package:build@/),
          });

          expect(notifications.find(notification => notification.type === `taskCompleted`)).toMatchObject({
            type: `taskCompleted`,
            taskId: expect.stringMatching(/^test-package:build@/),
            exitCode: 0,
          });

          const lines = notifications.filter(notification => notification.type === `taskOutputLine`);
          expect(lines.map(({line, index}) => ({line, index}))).toEqual([
            {line: `line 1`, index: 0},
            {line: `line 2`, index: 1},
          ]);

          // The lines the daemon buffered carry the same indices, which is
          // what tells the clients which notifications they already have
          await expect(client.request({type: `getTaskOutput`, taskId: lines[0].taskId})).resolves.toMatchObject({
            type: `taskOutput`,
            lines: [
              {line: `line 1`, index: 0},
              {line: `line 2`, index: 1},
            ],
          });
        } finally {
          client.close();
        }
      })),
    );

    test(
      `it should let the interfaces watch the status of the tasks without their output`,
      makeTemporaryEnv({
        name: `test-package`,
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        await xfs.writeFilePromise(ppath.join(path, `taskfile`), [
          `build:`,
          `  echo "building"`,
        ].join(`\n`));

        await run(`install`);

        const {stdout} = await runSwitch(`switch`, `daemon`, `--open`);
        const client = await connectToDaemon(stdout.trim().split(`\n`)[0]!);

        try {
          await expect(client.request({type: `watchTasks`, output: false})).resolves.toEqual({type: `tasksWatched`});

          await runSwitch(`tasks`, `run`, `build`);

          await waitUntil(() => client.notifications().some(notification => notification.type === `taskCompleted`));

          const types = client.notifications().map(notification => notification.type);
          expect(types).toContain(`taskStarted`);
          expect(types).toContain(`taskCompleted`);
          expect(types).not.toContain(`taskOutputLine`);
        } finally {
          client.close();
        }
      })),
    );

    test(
      `it should tell the interfaces which tasks are persistent, and report the ones annotated with @long-lived`,
      makeTemporaryMonorepoEnv({
        name: `test-package`,
        workspaces: [`packages/*`],
      }, {
        [`packages/legacy`]: {name: `legacy`},
      }, cleanupDaemon(async ({path, run, runSwitch}) => {
        await xfs.writeFilePromise(ppath.join(path, `taskfile`), [
          `@persistent`,
          `dev:`,
          `  sleep 60`,
          ``,
          `build:`,
          `  echo "building"`,
        ].join(`\n`));

        await xfs.writeFilePromise(ppath.join(path, `packages/legacy/taskfile`), [
          `@long-lived`,
          `dev:`,
          `  sleep 60`,
        ].join(`\n`));

        await run(`install`);

        const {stdout} = await runSwitch(`switch`, `daemon`, `--open`);
        const client = await connectToDaemon(stdout.trim().split(`\n`)[0]!);

        try {
          await expect(client.request({type: `listDeclaredTasks`})).resolves.toEqual({
            type: `declaredTaskList`,
            tasks: [
              {workspace: `legacy`, taskName: `dev`, isPersistent: false},
              {workspace: `test-package`, taskName: `build`, isPersistent: false},
              {workspace: `test-package`, taskName: `dev`, isPersistent: true},
            ],
            errors: [
              {workspace: `legacy`, message: `Task 'legacy:dev' is annotated with '@long-lived', which has been renamed to '@persistent'`},
            ],
          });
        } finally {
          client.close();
        }
      })),
    );
  });
});
