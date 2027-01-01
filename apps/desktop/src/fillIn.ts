import { startTransition, useEffect, useState, type Dispatch, type SetStateAction } from "react";

/** How many of `total` rows to draw: `first` at once, then at least `step` more at a time, each in a transition. A long list shows
 * (and answers keys) at once and fills in behind, instead of blocking the window for as long as it takes to build every row.
 * Each step doubles the list: every step lays out the whole table again, so fixed steps took quadratic time. */
export function useFillIn(total: number, first: number, step: number): [number, Dispatch<SetStateAction<number>>] {
  const [count, setCount] = useState(first);
  useEffect(() => {
    if (count >= total) return;
    const next = setTimeout(() => startTransition(() => setCount((n) => n + Math.max(step, n))), 0);
    return () => clearTimeout(next);
  }, [count, total, step]);
  return [Math.min(count, total), setCount];
}
