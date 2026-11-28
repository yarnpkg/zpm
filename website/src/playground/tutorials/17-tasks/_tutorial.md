Scripts are fine as long as they're independent from each other. In practice they rarely are: tests need a build, which needs generated code, which needs the build of another package… Chaining scripts with `&&` gets old quickly.

*Tasks* are Yarn's answer. They're defined in a [taskfile](file:taskfile), where each task lists the ones it depends on, followed by the commands it runs.

## Run a task

Here, `build` depends on `lint` and `typecheck`.

```sh
yarn tasks run build
```

Yarn ran the two dependencies first, one after the other, then the build itself.

## Run dependencies in parallel

Linting and typechecking don't depend on each other, so there's no reason to wait for one before starting the other. Mark a dependency with `&` to let it run alongside its neighbours: in the [taskfile](file:taskfile), change the first line of the `build` task:

```diff
-build: lint typecheck
+build: lint& typecheck&
   mkdir -p dist
```

<!-- check: parallel -->

Then run it again.

```sh
yarn tasks run build
```

## Add a task

Dependencies are followed all the way down. Add a `test` task at the end of the [taskfile](file:taskfile):

```diff
   echo "Wrote dist/bundle.txt"
 
+test: build
+  echo "All tests passed" > dist/report.txt
+  echo "Wrote dist/report.txt"
```

<!-- check: test-task -->

Asking for the tests now takes care of everything they need.

```sh
yarn tasks run test
```

> In a monorepo each workspace has its own taskfile, and tasks can depend on those of other workspaces: `build: @acme/utils:build`. That's how Yarn builds packages in the right order, and in parallel whenever it can. More in [Task dependencies](/concepts/tasks).
