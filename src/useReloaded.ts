import { useCallback, useEffect, useRef, useState } from "react";

/** What `fetch` answered last, `initial` until the first answer, and a way to
 * ask again. A reload that fails keeps what was there. `fetch` must not
 * change. */
export function useReloaded<T>(
  fetch: () => Promise<T>,
  initial: T,
): [T, () => void] {
  const [data, setData] = useState(initial);
  const asking = useRef(false);
  const again = useRef(false);
  // One request at a time: events come in bursts.
  const load = useCallback(async () => {
    again.current = true;
    if (asking.current) return;
    asking.current = true;
    while (again.current) {
      again.current = false;
      try {
        const next = await fetch();
        // Most reloads bring nothing new: nothing is drawn again for them.
        setData((old) =>
          JSON.stringify(old) === JSON.stringify(next) ? old : next,
        );
      } catch {}
    }
    asking.current = false;
  }, [fetch]);
  useEffect(() => void load(), [load]);
  return [data, load];
}
