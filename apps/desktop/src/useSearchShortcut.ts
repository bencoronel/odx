import { useEffect, type RefObject } from "react";
import { modalOpen } from "./modal";
import { usePageVisible } from "./pageVisibility";

/** Ctrl+F or / focuses the page's search box while the page is on screen. `shiftToo`: Ctrl+Shift+F as well. */
export function useSearchShortcut(search: RefObject<HTMLInputElement | null>, shiftToo = false) {
  const pageVisible = usePageVisible();
  useEffect(() => {
    if (!pageVisible) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.altKey || modalOpen()) return;
      // Shift is allowed alone: "/" needs it on layouts such as Spanish (Shift+7).
      const command = event.ctrlKey || event.metaKey;
      if (command && event.shiftKey && !shiftToo) return;
      const key = event.key.toLowerCase();
      const typing = event.target instanceof Element && event.target.closest("input, textarea, select, [contenteditable]");
      if (!((command && key === "f") || (!command && key === "/" && !typing)) || !search.current) return;
      event.preventDefault();
      search.current.focus();
      search.current.select();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [pageVisible, search, shiftToo]);
}
