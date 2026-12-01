import { createContext, useContext, useEffect, useRef } from "react";

/** Pages stay mounted once visited; this tells a page whether it is the one on screen. */
const PageVisible = createContext(true);
export const PageVisibleProvider = PageVisible.Provider;
export const usePageVisible = () => useContext(PageVisible);

/** Run `fn` each time the page becomes visible again (not on mount), to refresh data in the background. */
export function useOnShow(fn: () => void) {
  const visible = usePageVisible();
  const latest = useRef(fn);
  latest.current = fn;
  const was = useRef(visible);
  useEffect(() => {
    if (visible && !was.current) latest.current();
    was.current = visible;
  }, [visible]);
}

/** Keep the latest function behind a stable identity, so memoized pages do not re-render for new closures. */
export function useStable<A extends unknown[], R>(fn: (...args: A) => R): (...args: A) => R {
  const latest = useRef(fn);
  latest.current = fn;
  const stable = useRef((...args: A) => latest.current(...args));
  return stable.current;
}
