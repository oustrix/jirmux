import { useCallback, useEffect, useRef, useState } from "react";

/** What `fetch` answered last, `initial` until the first answer, and a way to
 * ask again. A reload that fails keeps what was there. `fetch` must not
 * change. */
export function useReloaded<T>(
  fetch: () => Promise<T>,
  initial: T,
): [T, () => void] {
  const [data, setData] = useState(initial);
  const reqId = useRef(0);
  const load = useCallback(() => {
    const id = ++reqId.current;
    fetch()
      .then((next) => {
        if (id !== reqId.current) return;
        // Most reloads bring nothing new: nothing is drawn again for them.
        setData((old) =>
          JSON.stringify(old) === JSON.stringify(next) ? old : next,
        );
      })
      .catch(() => {});
  }, [fetch]);
  useEffect(load, [load]);
  return [data, load];
}
