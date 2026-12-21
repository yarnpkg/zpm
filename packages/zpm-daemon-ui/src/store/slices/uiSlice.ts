import {createSlice, type PayloadAction} from '@reduxjs/toolkit';

import type {RootState}                  from '../index';

export type TaskListView = `all` | `active` | `persistent`;

export interface Toast {
  id: number;
  tone: `info` | `success` | `danger`;
  title: string;
  message?: string;
}

export interface UiSliceState {
  filter: string;
  view: TaskListView;
  collapsedWorkspaces: Array<string>;
  paletteOpen: boolean;
  toasts: Array<Toast>;
  nextToastId: number;
}

const initialState: UiSliceState = {
  filter: ``,
  view: `all`,
  collapsedWorkspaces: [],
  paletteOpen: false,
  toasts: [],
  nextToastId: 1,
};

export const uiSlice = createSlice({
  name: `ui`,
  initialState,
  reducers: {
    setFilter(state, action: PayloadAction<string>) {
      state.filter = action.payload;
    },
    setView(state, action: PayloadAction<TaskListView>) {
      state.view = action.payload;
    },
    toggleWorkspace(state, action: PayloadAction<string>) {
      const idx = state.collapsedWorkspaces.indexOf(action.payload);
      if (idx === -1) {
        state.collapsedWorkspaces.push(action.payload);
      } else {
        state.collapsedWorkspaces.splice(idx, 1);
      }
    },
    setPaletteOpen(state, action: PayloadAction<boolean>) {
      state.paletteOpen = action.payload;
    },
    showToast(state, action: PayloadAction<Omit<Toast, `id`>>) {
      state.toasts.push({...action.payload, id: state.nextToastId++});
      if (state.toasts.length > 4) {
        state.toasts.shift();
      }
    },
    dismissToast(state, action: PayloadAction<number>) {
      state.toasts = state.toasts.filter(toast => toast.id !== action.payload);
    },
  },
});

export const {setFilter, setView, toggleWorkspace, setPaletteOpen, showToast, dismissToast} = uiSlice.actions;

export const selectFilter = (state: RootState) => state.ui.filter;
export const selectView = (state: RootState) => state.ui.view;
export const selectCollapsedWorkspaces = (state: RootState) => state.ui.collapsedWorkspaces;
export const selectPaletteOpen = (state: RootState) => state.ui.paletteOpen;
export const selectToasts = (state: RootState) => state.ui.toasts;
