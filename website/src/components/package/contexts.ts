import {createContext, useContext}                 from 'react';

import type {BrandIcons, Octicons, PackageContext} from './types';

export const IconCtx = createContext<{brand: BrandIcons, oct: Octicons}>(null!);

export function useIcons() {
  return useContext(IconCtx);
}

export const PackageCtx = createContext<PackageContext>(null!);

export function usePackageContext() {
  return useContext(PackageCtx);
}
