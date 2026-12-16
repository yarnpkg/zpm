import {createRouter, createRoute, createRootRoute, useRouter, useRouterState} from '@tanstack/react-router';
import {useCallback}                                                           from 'react';

const rootRoute = createRootRoute();

export const splatRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: `/package/$`,
});

export const routeTree = rootRoute.addChildren([splatRoute]);

let routerInstance: ReturnType<typeof createRouter> | null = null;

export function getRouter() {
  if (!routerInstance)
    routerInstance = createRouter({routeTree});

  return routerInstance;
}

declare module '@tanstack/react-router' {
  interface Register {
    router: ReturnType<typeof createRouter<typeof routeTree>>;
  }
}

/**
 * The path of the page as the browser has it: unlike the splat parameter,
 * reserved characters are still encoded (a scoped base is `@scope%2Fname`).
 */
export function usePackagePathname() {
  return useRouterState({select: state => state.location.pathname});
}

export function usePackageNavigate() {
  const router = useRouter();
  return useCallback((path: string, {replace = false}: {replace?: boolean} = {}) => {
    if (replace)
      router.history.replace(path);
    else
      router.history.push(path);


    router.load();
  }, [router]);
}

/** A link to another package page, followed without reloading the page. */
export function PackageLink({to, onClick, ...props}: React.AnchorHTMLAttributes<HTMLAnchorElement> & {to: string}) {
  const nav = usePackageNavigate();

  return (
    <a
      {...props}
      href={to}
      onClick={event => {
        onClick?.(event);

        // Opening the link elsewhere is left to the browser.
        if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey)
          return;

        event.preventDefault();
        nav(to);
      }}
    />
  );
}
