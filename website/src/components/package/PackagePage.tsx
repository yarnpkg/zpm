import {RouterProvider}            from '@tanstack/react-router';
import {useMemo}                   from 'react';

import type {PlaygroundIcons}      from '../playground/icons';
import type {PlaygroundYarn}       from '../playground/yarn';

import {PackagePageInner}          from './PackagePageInner';
import {IconCtx, PackageCtx}       from './contexts';
import {splatRoute, getRouter}     from './router';
import type {BrandIcons, Octicons} from './types';

splatRoute.update({component: PackagePageInner});

export default function PackagePage({brandIcons, octicons, playgroundIcons, yarn}: {
  brandIcons: BrandIcons;
  octicons: Octicons;
  playgroundIcons: PlaygroundIcons;
  yarn: PlaygroundYarn;
}) {
  const ctx = useMemo(() => ({brandIcons, octicons, playgroundIcons, yarn}), [brandIcons, octicons, playgroundIcons, yarn]);
  const icons = useMemo(() => ({brand: brandIcons, oct: octicons}), [brandIcons, octicons]);
  const router = useMemo(() => getRouter(), []);

  return (
    <PackageCtx.Provider value={ctx}>
      <IconCtx.Provider value={icons}>
        <RouterProvider router={router}/>
      </IconCtx.Provider>
    </PackageCtx.Provider>
  );
}
