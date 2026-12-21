import {configureStore}  from '@reduxjs/toolkit';

import {connectionSlice} from './slices/connectionSlice';
import {historySlice}    from './slices/historySlice';
import {metaSlice}       from './slices/metaSlice';
import {readmeSlice}     from './slices/readmeSlice';
import {statsSlice}      from './slices/statsSlice';
import {tasksSlice}      from './slices/tasksSlice';
import {uiSlice}         from './slices/uiSlice';

export const store = configureStore({
  reducer: {
    connection: connectionSlice.reducer,
    meta: metaSlice.reducer,
    tasks: tasksSlice.reducer,
    stats: statsSlice.reducer,
    history: historySlice.reducer,
    readme: readmeSlice.reducer,
    ui: uiSlice.reducer,
  },
});

export type RootState = ReturnType<typeof store.getState>;
export type AppDispatch = typeof store.dispatch;
