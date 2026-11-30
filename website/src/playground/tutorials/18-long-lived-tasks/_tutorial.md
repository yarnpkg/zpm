Some tasks don't end: a development server, a test runner in watch mode, a compiler waiting for files to change. Run like the tasks of the previous tutorial, they would keep the terminal busy for as long as they run.

*Long-lived* tasks run in the background instead, once for the whole project, until they're stopped. This project is a small TypeScript program: let's keep its compiler running.

## Install the project

[package.json](file:package.json) depends on TypeScript, and on Node.js to run it, as seen in a previous tutorial. The program itself is in [src/index.ts](file:src/index.ts), and [tsconfig.json](file:tsconfig.json) has TypeScript compile it to a `dist` folder.

```sh
yarn install
```

Node.js weighs over a hundred megabytes, which is why this install takes a little while.

## Keep the compiler running

`tsc --watch` compiles the project, then waits for its files to change to compile them again. Declare it as a task in the [taskfile](file:taskfile):

```diff
 # The tasks of the project
+
+@long-lived
+watch:
+  yarn tsc --watch --preserveWatchOutput
```

<!-- check: watch-task -->

- `@long-lived` is what lets the task keep running once you're done looking at it.
- Commands of a task get the binaries of the project through `yarn`, which also runs them with the project's Node.js: hence `yarn tsc`.
- `--preserveWatchOutput` keeps `tsc` from clearing the screen each time it compiles.

Run the task. Its first compilation takes about a minute in this sandbox, after which it doesn't end by itself: once `tsc` says it's watching for file changes, press `Ctrl+C`.

```sh interactive="Watching for file changes"
yarn tasks run watch
```

`Ctrl+C` didn't stop `tsc`: it detached the terminal from it, as Yarn said. Tasks run in a daemon, a process Yarn starts in the background on the first `yarn tasks` command; the task is still running there. Without `@long-lived`, `Ctrl+C` would have stopped it, like it stops any other task.

## See what's running

`yarn tasks` lists the long-lived tasks of the project that are running.

```sh
yarn tasks
```

There's one, and only ever one: running `yarn tasks run watch` again would attach the terminal to that instance rather than start a second compiler. The task belongs to the project, not to the terminal that started it.

## Make a mistake

Have the program greet the world with some more enthusiasm. In [src/index.ts](file:src/index.ts):

```diff typescript
 import {greet} from './greet';

-console.log(greet(`world`));
+console.log(greet(`world`, `!!!`));
```

<!-- check: mistake -->

Nothing showed up in the terminal, and yet `tsc` saw the change: it compiled the project again, in the background, and found that `greet` takes a single argument. What it prints goes to the daemon, which keeps it for whoever asks.

## Follow the tasks from the terminal

`yarn tasks ui` opens an interface to the tasks of the project. The tasks are on the left (`↑` and `↓` select them), and the output of the selected one on the right, as it comes, whichever command started the task. Run it: `watch`, the only task so far, is selected, and the error is there.

Keep the interface open, and let `greet` take that second argument, in [src/greet.ts](file:src/greet.ts):

```diff typescript
-export const greet = (name: string) => `Hello, ${name}!`;
+export const greet = (name: string, mark = `!`) => `Hello, ${name}${mark}`;
```

<!-- check: fix -->

Saving the file is enough: `tsc` compiles the project again, and the interface shows it found no errors this time. Press `q` to quit.

```sh interactive
yarn tasks ui
```

Quitting the interface didn't stop the task either. Besides following them, the interface runs, stops and restarts tasks (`Enter`, `s` and `r`), and browses their previous runs (`[` and `]`); `?` lists all of its keys. On your machine, `yarn daemon` opens the same thing in your browser.

## Depend on the compiler

A task depending on a long-lived one doesn't wait for it to end, since it never does. Add one that runs the compiled program:

```diff
 @long-lived
 watch:
   yarn tsc --watch --preserveWatchOutput
+
+start: watch
+  yarn node dist/index.js
```

<!-- check: start-task -->

Then run it.

```sh
yarn tasks run start
```

The program ran at once, with the change you made, and the command ended — while `watch` didn't. `start` used the instance of `watch` that was already running, rather than starting another one.

Had `watch` not been running, Yarn would have started it, then `start` once `watch` had been running for a warm-up period: a second, by default, which the [`daemonDefaultWarmupPeriod`](/configuration/yarnrc#field-daemondefaultwarmupperiod) setting changes. It's a delay rather than a signal; a compiler slower than that to write its files would have `start` run too early.

## Stop the compiler

A long-lived task keeps running until it's stopped.

```sh
yarn tasks stop watch
```

`yarn tasks` doesn't list it anymore, and the files of `src` can change without anything noticing.

> [Task dependencies](/concepts/tasks#long-lived-tasks) has more about long-lived tasks, and about the interfaces that follow the tasks of a project.
