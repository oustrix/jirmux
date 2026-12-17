import type { IssueDetails } from "../api";
import type { ApiError } from "../errors";
import ErrorBanner from "./ErrorBanner";
import JiraHtml from "./JiraHtml";

interface Props {
  details: IssueDetails | null;
  error: ApiError | null;
  onRetry: () => void;
}

/** The issue description as Jira renders it; the backend has cleaned the HTML. */
export default function DescriptionTab({ details, error, onRetry }: Props) {
  const html = details?.description_html ?? null;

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
  return <JiraHtml html={html} />;
}
