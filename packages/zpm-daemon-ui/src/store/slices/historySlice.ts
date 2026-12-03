import {createSelector, createSlice, type PayloadAction} from '@reduxjs/toolkit';

import type {TaskEvent}                                  from '../../generated/daemon-protocol';
import {buildRuns, isActiveStatus, type Run}             from '../../lib/runs';
import type {RootState}                                  from '../index';

import {selectDeclaredTasks}                             from './tasksSlice';

/** The daemon keeps the last 1000 events; so do we. */
const MAX_EVENTS = 1000;

export interface HistorySliceState {
  events: Array<TaskEvent>;
  loading: boolean;
  loaded: boolean;
}

const initialState: HistorySliceState = {
  events: [],
  loading: false,
  loaded: false,
};

export const historySlice = createSlice({
  name: `history`,
  initialState,
  reducers: {
    fetchHistoryStarted(state) {
      state.loading = true;
    },
    fetchHistorySucceeded(state, action: PayloadAction<{events: Array<TaskEvent>}>) {
      // The watch is set up before the history is requested, so the history
      // already contains whatever got notified in between.
      state.events = action.payload.events.slice(-MAX_EVENTS);
      state.loading = false;
      state.loaded = true;
    },
    fetchHistoryFailed(state) {
      state.loading = false;
    },
    taskEventReceived(state, action: PayloadAction<TaskEvent>) {
      state.events.push(action.payload);
      if (state.events.length > MAX_EVENTS) {
        state.events.splice(0, state.events.length - MAX_EVENTS);
      }
    },
    clearHistory() {
      return initialState;
    },
  },
});

export const {
  fetchHistoryStarted, fetchHistorySucceeded, fetchHistoryFailed,
  taskEventReceived,
  clearHistory,
} = historySlice.actions;

// --- Selectors ---

export const selectHistoryEvents = (state: RootState) => state.history.events;
export const selectHistoryLoading = (state: RootState) => state.history.loading;
export const selectHistoryLoaded = (state: RootState) => state.history.loaded;

export const selectPersistentKeys = createSelector(
  selectDeclaredTasks,
  tasks => new Set(tasks.filter(task => task.isPersistent).map(task => `${task.workspace}:${task.taskName}`)),
);

/** All runs, the most recent first. */
export const selectRuns = createSelector(
  [selectHistoryEvents, selectPersistentKeys],
  (events, persistentKeys) => buildRuns(events, persistentKeys).reverse(),
);

export const selectRunsById = createSelector(
  selectRuns,
  runs => new Map(runs.map(run => [run.id, run])),
);

/** Runs grouped by task key (`workspace:task`), the most recent first. */
export const selectRunsByTask = createSelector(
  selectRuns,
  runs => {
    const map = new Map<string, Array<Run>>();
    for (const run of runs) {
      let list = map.get(run.taskKey);
      if (!list) {
        list = [];
        map.set(run.taskKey, list);
      }
      list.push(run);
    }
    return map;
  },
);

export const selectActiveRuns = createSelector(
  selectRuns,
  runs => runs.filter(run => isActiveStatus(run.status)),
);
