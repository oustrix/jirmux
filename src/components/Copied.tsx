import { useState } from "react";
import { copyRich } from "../clipboard";
import { toApiError } from "../errors";
import JiraHtml from "./JiraHtml";

/** A text for Jira, to be pasted there by hand. */
export function Copied({ html, wiki }: { html: string; wiki: string }) {
  // What was copied: another text is not on the clipboard yet.
  const [copied, setCopied] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const copy = () => {
    setError(null);
    copyRich(wiki, html).then(
      () => setCopied(wiki),
      (e) => setError(toApiError(e).message),
    );
  };
  return (
    <>
      <div className="pl-acts">
        <button type="button" onClick={copy}>
          {copied === wiki ? "Copied" : "Copy"}
        </button>
        <span className={error ? "pl-err" : "muted"} role="status">
          {error ? `Not copied: ${error}` : "Paste it into the issue"}
        </span>
      </div>
      <JiraHtml html={html} />
    </>
  );
}
