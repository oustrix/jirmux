import { type MouseEvent, useLayoutEffect, useRef, useState } from "react";
import { openUrl } from "../api";
import { toApiError } from "../errors";
import ErrorBanner from "./ErrorBanner";

/** Sanitized HTML in the Jira style: links open outside, missing images get a placeholder. */
export default function JiraHtml({
  html,
  className = "",
}: {
  html: string;
  className?: string;
}) {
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

  return (
    <>
      {linkError && (
        <ErrorBanner message={linkError} onDismiss={() => setLinkError(null)} />
      )}
      {/* biome-ignore lint/a11y/useKeyWithClickEvents lint/a11y/noStaticElementInteractions: delegated clicks on links inside the HTML */}
      <div
        ref={box}
        className={`jira-content ${className}`.trim()}
        onClick={onClick}
        // biome-ignore lint/security/noDangerouslySetInnerHtml: sanitized by the backend (ammonia)
        dangerouslySetInnerHTML={{ __html: html }}
      />
    </>
  );
}
