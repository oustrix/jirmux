interface Props {
  message: string;
  /** What a program said about it, line by line. */
  detail?: string;
  onDismiss?: () => void;
}

/** An inline error; dismissable when `onDismiss` is given. */
export default function ErrorBanner({ message, detail, onDismiss }: Props) {
  return (
    <div className="error-banner" role="alert">
      <span>
        {message}
        {detail && <pre>{detail}</pre>}
      </span>
      {onDismiss && (
        <button type="button" aria-label="Dismiss" onClick={onDismiss}>
          ✕
        </button>
      )}
    </div>
  );
}
