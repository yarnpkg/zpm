import {PortablePath, xfs} from '@yarnpkg/fslib';

import {Run}               from './tests';

export type TaskEvent = {
  date: number;
  contextualTaskId: string;
  state: {type: string, pid?: number};
};

/**
 * Poll until the predicate holds or the deadline expires. It doesn't throw on
 * timeout: the assertions that follow report what went wrong.
 *
 * Prefer it over a fixed delay whenever a test needs something to have
 * happened: starting the daemon, a shell, or a program takes an order of
 * magnitude longer on a loaded CI runner than on a development machine.
 */
export async function waitUntil(predicate: () => Promise<boolean>, timeout = 10000) {
  const deadline = Date.now() + timeout;

  while (!await predicate() && Date.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 100));
  }
}

export async function getTaskHistory(runSwitch: Run): Promise<Array<TaskEvent>> {
  const {stdout} = await runSwitch(`tasks`, `history`, `--json`);
  return stdout.trim().split(`\n`).filter(Boolean).map(line => JSON.parse(line));
}

/**
 * Wait until the daemon recorded that a task entered the given state, and
 * return the history at that point.
 *
 * The daemon must have been opened beforehand (`switch daemon --open`). Any
 * command that needs the daemon starts one when there's none yet, so polling
 * right after `tasks run` could otherwise start a second one next to the one
 * the run is starting.
 */
export async function waitForTaskState(runSwitch: Run, taskName: string, type: string): Promise<Array<TaskEvent>> {
  let history: Array<TaskEvent> = [];

  await waitUntil(async () => {
    history = await getTaskHistory(runSwitch);
    return history.some(event => event.contextualTaskId.includes(`:${taskName}@`) && event.state.type === type);
  });

  return history;
}

/**
 * Wait for a task to increment the counter kept in a file that initially
 * contains 0, and return its value. The file is empty for a short time while
 * the shell writes into it, which isn't a value.
 */
export async function waitForCounter(counterFile: PortablePath): Promise<string> {
  let count = ``;

  await waitUntil(async () => {
    count = (await xfs.readFilePromise(counterFile, `utf8`)).trim();
    return count !== `` && count !== `0`;
  });

  return count;
}
