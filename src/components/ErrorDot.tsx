/** Red marker that reveals the error message on hover. */
export default function ErrorDot({ message }: { message: string }) {
  return (
    <span className="error-dot">
      <span className="dot error" />
      <span className="error-tip" role="tooltip">
        {message}
      </span>
    </span>
  );
}
