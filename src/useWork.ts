import { type ApiError, toApiError } from "./errors";
import { useKept } from "./useKept";

interface Work {
  busy: boolean;
  error: ApiError | null;
}
const IDLE: Work = { busy: false, error: null };

/** Something slow that goes on when the user leaves the page. */
export function useWork(key: string, onEnd: () => void) {
  const [work, setWork] = useKept<Work>(key, IDLE);
  const run = async (job: () => Promise<void>) => {
    setWork({ busy: true, error: null });
    try {
      await job();
      setWork(IDLE);
    } catch (e) {
      setWork({ busy: false, error: toApiError(e) });
    }
    onEnd();
  };
  return { ...work, run, dismiss: () => setWork(IDLE) };
}
