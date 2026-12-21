import {createRootRoute, createRoute, createRouter, createHashHistory} from '@tanstack/react-router';

import {AppShell}                                                      from './components/app-shell';
import {consumeConnectionParams}                                       from './lib/daemon';
import {HistoryRoute}                                                  from './routes/history';
import {OverviewRoute}                                                 from './routes/overview';
import {TasksRoute}                                                    from './routes/tasks';

export interface TasksSearch {
  /** The selected task, as `workspace:task`. */
  task?: string;
  /** The selected run; the latest one (and the next ones) when unset. */
  run?: string;
}

const rootRoute = createRootRoute({
  component: AppShell,
});

const overviewRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: `/`,
  component: OverviewRoute,
});

const tasksRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: `/tasks`,
  component: TasksRoute,
  validateSearch: (search: Record<string, unknown>): TasksSearch => ({
    task: typeof search.task === `string` && search.task !== `` ? search.task : undefined,
    run: typeof search.run === `string` && search.run !== `` ? search.run : undefined,
  }),
});

const historyRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: `/history`,
  component: HistoryRoute,
});

const routeTree = rootRoute.addChildren([
  overviewRoute,
  tasksRoute,
  historyRoute,
]);

// The daemon serves the panel at its root, with the auth token in the query
// string; the routes live in the hash so that the daemon doesn't have to know
// about them, and the token leaves the address before the router reads it.
consumeConnectionParams();

export const router = createRouter({
  routeTree,
  history: createHashHistory(),
  defaultPreload: false,
});

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
