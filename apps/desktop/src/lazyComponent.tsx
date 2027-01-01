import { useEffect, useState, type ComponentType, type ReactNode } from "react";

/** A component in its own chunk, loaded on first use or ahead with `prefetch`; `fallback` shows meanwhile.
    Not React.lazy: once Suspense shows a fallback, React holds the content back for 300 ms even if the chunk took 10.
    A chunk that fails to load throws while rendering, for the nearest error boundary. */
export function lazyComponent<P extends object>(load: () => Promise<{ default: ComponentType<P> }>) {
  let ready: ComponentType<P> | undefined;
  const get = () => load().then((module) => { ready = module.default; });
  function Loaded({ fallback = null, ...props }: P & { fallback?: ReactNode }) {
    // Chosen once: swapping the component type later would remount what is on screen.
    const [Component, setComponent] = useState<ComponentType<P> | undefined>(() => ready);
    const [failure, setFailure] = useState<{ reason: unknown } | null>(null);
    useEffect(() => {
      if (Component) return;
      let live = true;
      get().then(() => { if (live) setComponent(() => ready); }, (reason: unknown) => { if (live) setFailure({ reason }); });
      return () => { live = false; };
    }, [Component]);
    if (failure) throw failure.reason;
    return Component ? <Component {...props as unknown as P} /> : fallback;
  }
  return Object.assign(Loaded, { prefetch: () => get().catch(() => undefined) });
}
