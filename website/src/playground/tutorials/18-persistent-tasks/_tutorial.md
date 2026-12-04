Some tasks never exit on their own: a dev server, a test watcher, or a compiler watching for file edits. Run like the one-shot tasks in the previous tutorial, they would tie up your terminal as long as they run.

*Persistent* tasks run in the background instead—one shared instance per project—until you stop them. This project is a small TypeScript program; let's run its compiler in watch mode.

## Install the project

[package.json](file:package.json) depends on TypeScript, and [.node-version](file:.node-version) provides Node.js lazily on first use. The source lives in [src/index.ts](file:src/index.ts), and [tsconfig.json](file:tsconfig.json) compiles it into `dist`.

```sh
yarn install
```

TypeScript is installed, while Node.js stays lazy until the first command actually runs it.

## Start the compiler in watch mode

`tsc --watch` compiles the project and then watches for file changes. Declare it as a `@persistent` task in [taskfile](file:taskfile):

```diff
 # The tasks of the project
+
+@persistent
+watch:
+  yarn tsc --watch --preserveWatchOutput
```

<!-- check: watch-task -->

- `@persistent` lets the task keep running in the background after you detach.
- `yarn tsc` runs TypeScript using the project's locked Node.js.
- `--preserveWatchOutput` stops `tsc` from clearing the screen between rebuilds.

Start the task. On this first run Yarn downloads Node.js lazily and runs `tsc`'s initial compilation (which takes about a minute in the browser's emulated CPU). Once `tsc` prints `Watching for file changes`, press `Ctrl+C` to detach:

```sh interactive="Watching for file changes"
yarn tasks run watch
```

`Ctrl+C` didn't kill `tsc`—it only detached your terminal. Tasks run inside a background daemon that Yarn starts automatically on the first `yarn tasks` call, so `watch` is still running there. Without `@persistent`, `Ctrl+C` would have stopped it.

## See what's running

`yarn tasks` lists every persistent task currently running in the project:

```sh
yarn tasks
```

There's one instance—and there will only ever be one. Running `yarn tasks run watch` again reattaches your terminal to the existing compiler instead of spawning a second one.

## Introduce a type error

Update [src/index.ts](file:src/index.ts) to pass a second argument to `greet`:

```diff typescript
 import {greet} from './greet';

-console.log(greet(`world`));
+console.log(greet(`world`, `!!!`));
```

<!-- check: mistake -->

Nothing appears in your terminal, yet `tsc` noticed the save and started recompiling in the background (finding that `greet` only accepts one argument). Its output is captured by the daemon, ready for you to inspect—note that recompilation can take a few seconds inside the sandbox.

## Follow and fix it in the terminal UI

`yarn tasks ui` opens an interactive terminal interface listing every task on the left (`↑` / `↓` to select) and streaming the selected task's output on the right.

Do these in order:

1. Click **Run** below to open `yarn tasks ui` and see `tsc`'s type error on the right.
2. While the interface stays open, update [src/greet.ts](file:src/greet.ts) to accept the second argument:

```diff typescript
-export const greet = (name: string) => `Hello, ${name}!`;
+export const greet = (name: string, mark = `!`) => `Hello, ${name}${mark}`;
```

<!-- check: fix -->

3. Watch `tsc` recompile with zero errors, then press `q` to quit the UI.

```sh interactive
yarn tasks ui
```

Quitting the interface leaves `watch` running in the daemon. From `yarn tasks ui`, you can also run, stop, and restart tasks (`Enter`, `s`, `r`) or browse earlier runs (`[` and `]`); press `?` for all shortcuts. On your own machine, `yarn daemon` opens the same panel in a browser.

## Depend on the watcher

A task that depends on a persistent task doesn't wait for it to exit. Add a `start` task that runs the compiled output:

```diff
 @persistent
 watch:
   yarn tsc --watch --preserveWatchOutput
+
+start: watch
+  yarn node dist/index.js
```

<!-- check: start-task -->

Run it:

```sh
yarn tasks run start
```

The compiled program ran right away with your updated greeting and exited—while `watch` kept running. `start` reused the already-running `watch` instance instead of starting a new one.

Had `watch` not been running yet, Yarn would have started it and waited through a short warm-up delay (one second by default, configurable via [`daemonDefaultWarmupPeriod`](/configuration/yarnrc#field-daemondefaultwarmupperiod)) before launching `start`. Because it's a fixed timer rather than a readiness signal, a slow initial compile can finish after the warm-up expires.

## Stop the compiler

A persistent task keeps running until you stop it explicitly:

```sh
yarn tasks stop watch
```

`yarn tasks` no longer lists `watch`, and editing files in `src/` won't trigger any rebuilds.

> See [Task dependencies](/concepts/tasks#persistent-tasks) for more on persistent tasks and the daemon UI.
