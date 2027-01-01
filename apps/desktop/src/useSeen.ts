import { useEffect, useRef, useState } from "react";

/** Whether the element with `ref` has been near the viewport, for work that off-screen rows can leave for later. */
export function useSeen<E extends Element>() {
  const ref = useRef<E>(null);
  const [seen, setSeen] = useState(() => typeof IntersectionObserver === "undefined");
  useEffect(() => {
    if (seen || !ref.current) return;
    const observer = new IntersectionObserver(
      (entries) => { if (entries.some((e) => e.isIntersecting)) { setSeen(true); observer.disconnect(); } },
      // Also inside scrolling lists and tables, which rootMargin does not reach; engines without it ignore it.
      { rootMargin: "120px", scrollMargin: "120px" },
    );
    observer.observe(ref.current);
    return () => observer.disconnect();
  }, [seen]);
  return { ref, seen };
}
