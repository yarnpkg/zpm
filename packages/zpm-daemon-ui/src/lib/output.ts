import type {DaemonNotification} from '../generated/daemon-protocol';

import type {DaemonConnection}   from './daemon';

export interface OutputLine {
  line: string;
  stream: string;
  index: number;
}

/**
 * Streams what a task printed: first the lines the daemon kept, then the ones
 * it notifies as they come. Each line carries its index among all the lines of
 * the task, which tells the notifications already in the buffer apart from the
 * new ones (the connection must be watching the tasks with their output).
 *
 * Returns a function that stops the stream.
 */
export function streamTaskOutput(
  daemon: DaemonConnection,
  taskId: string,
  onLines: (lines: Array<OutputLine>) => void,
): () => void {
  let cancelled = false;
  let lastIndex = -1;
  let pending: Array<OutputLine> | null = [];

  const unsubscribe = daemon.onNotification((notification: DaemonNotification) => {
    if (cancelled || notification.type !== `taskOutputLine` || notification.taskId !== taskId)
      return;

    const line = {line: notification.line, stream: notification.stream, index: notification.index};

    if (pending !== null) {
      pending.push(line);
    } else if (line.index > lastIndex) {
      lastIndex = line.index;
      onLines([line]);
    }
  });

  const flush = (buffered: Array<OutputLine>) => {
    if (cancelled)
      return;

    const lines: Array<OutputLine> = [];
    for (const line of [...buffered, ...pending ?? []]) {
      if (line.index > lastIndex) {
        lastIndex = line.index;
        lines.push(line);
      }
    }

    pending = null;
    if (lines.length > 0) {
      onLines(lines);
    }
  };

  daemon.getTaskOutput(taskId).then(flush, () => flush([]));

  return () => {
    cancelled = true;
    unsubscribe();
  };
}
