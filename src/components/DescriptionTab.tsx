import { type MouseEvent, useLayoutEffect, useRef, useState } from "react";
import { type IssueDetails, openUrl } from "../api";
import { type ApiError, toApiError } from "../errors";
import ErrorBanner from "./ErrorBanner";

interface Props {
  details: IssueDetails | null;
  error: ApiError | null;
  onRetry: () => void;
}

/** The issue description as Jira renders it; the backend has cleaned the HTML. */
export default function DescriptionTab({ details, error, onRetry }: Props) {
  const html = details?.description_html ?? null;
  const box = useRef<HTMLDivElement>(null);
  const [linkError, setLinkError] = useState<string | null>(null);

  // Images the backend could not inline come without `src`.
  // biome-ignore lint/correctness/useExhaustiveDependencies: re-run when the HTML is replaced
  useLayoutEffect(() => {
    for (const img of box.current?.querySelectorAll("img:not([src])") ?? []) {
      const ph = document.createElement("span");
      ph.className = "img-missing";
      ph.textContent = "Image — open in Jira";
      img.replaceWith(ph);
    }
  }, [html]);

  const onClick = (e: MouseEvent<HTMLDivElement>) => {
    const a = (e.target as Element).closest("a");
    if (!a) return;
    e.preventDefault();
    // The backend allows only http(s)/mailto links and checks again on open.
    const href = a.getAttribute("href");
    if (!href || href.startsWith("#")) return;
    setLinkError(null);
    openUrl(href).catch((err) => setLinkError(toApiError(err).message));
  };

  if (!details) {
    if (!error) return <div className="tab-pad muted">Loading…</div>;
    return (
      <div className="tab-pad">
        <ErrorBanner message={error.message} />
        <button type="button" onClick={onRetry}>
          Retry
        </button>
      </div>
    );
  }
  if (html === null) return <div className="tab-pad muted">No description</div>;
  return (
    <>
      {linkError && (
        <ErrorBanner message={linkError} onDismiss={() => setLinkError(null)} />
      )}
      {/* biome-ignore lint/a11y/useKeyWithClickEvents lint/a11y/noStaticElementInteractions: delegated clicks on links inside the HTML */}
      <div
        ref={box}
        className="jira-content"
        onClick={onClick}
        // biome-ignore lint/security/noDangerouslySetInnerHtml: sanitized by the backend (ammonia)
        dangerouslySetInnerHTML={{ __html: html }}
      />
    </>
  );
}
