import type { Voice } from "../useVoice";
import { minutes } from "../voice";

/** The microphone, and how the recording goes. */
export default function VoiceControl({
  voice,
  disabled,
  onStart,
}: {
  voice: Voice;
  disabled: boolean;
  /** To put the caret into the message: the Inbox keeps a row for it. */
  onStart: () => void;
}) {
  const recording = voice.state === "recording";
  const active = voice.state !== "idle";
  const start = () => {
    onStart();
    void voice.start();
  };
  return (
    <>
      {active && (
        <>
          <span className="voice-state" role="status">
            {recording ? (
              <>
                <span className="voice-dot" />
                {minutes(voice.seconds)}
              </>
            ) : voice.state === "starting" ? (
              "Starting…"
            ) : (
              "Recognising…"
            )}
          </span>
          <button type="button" onClick={voice.cancel}>
            Cancel
          </button>
        </>
      )}
      <button
        type="button"
        className="voice-button"
        aria-label={recording ? "Stop recording" : "Voice typing"}
        aria-pressed={recording}
        title="Hold Space to speak, or click to start and stop"
        // A recording can always be finished.
        disabled={!recording && (disabled || active)}
        // The caret stays in the message.
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => (recording ? void voice.stop() : start())}
      >
        <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
          <rect x="5.5" y="1" width="5" height="8.5" rx="2.5" />
          <path d="M3 7.5a5 5 0 0 0 10 0M8 12.5V15" />
        </svg>
      </button>
    </>
  );
}
