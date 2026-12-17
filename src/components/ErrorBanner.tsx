interface Props {
  message: string;
  onDismiss?: () => void;
}

/** An inline error; dismissable when `onDismiss` is given. */
export default function ErrorBanner({ message, onDismiss }: Props) {
  return (
    <div className="error-banner" role="alert">
      <span>{message}</span>
      {onDismiss && (
        <button type="button" aria-label="Dismiss" onClick={onDismiss}>
          ✕
        </button>
      )}
    </div>
  );
}
