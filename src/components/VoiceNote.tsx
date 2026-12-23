import { useEffect, useState } from "react";
import {
  cancelVoiceDownload,
  downloadVoiceModel,
  getVoiceModel,
  onVoiceModel,
  openMicrophoneSettings,
  type VoiceModel,
} from "../api";
import { type ApiError, toApiError } from "../errors";
import { useTauriEvent } from "../useTauriEvent";
import ErrorBanner from "./ErrorBanner";

interface Props {
  problem: ApiError;
  onDismiss: () => void;
}

/** Why nothing was typed by voice, and what helps. */
export default function VoiceNote({ problem, onDismiss }: Props) {
  if (problem.code === "no_model") return <ModelNote onDismiss={onDismiss} />;
  if (problem.code !== "no_mic_access")
    return <ErrorBanner message={problem.message} onDismiss={onDismiss} />;
  return (
    <div className="chat-note bad" role="alert">
      <span>{problem.message}.</span>
      <button
        type="button"
        onClick={() => void openMicrophoneSettings().catch(() => {})}
      >
        Open System Settings
      </button>
      <button type="button" onClick={onDismiss}>
        Dismiss
      </button>
    </div>
  );
}

function ModelNote({ onDismiss }: { onDismiss: () => void }) {
  const [model, setModel] = useState<VoiceModel | null>(null);
  const [error, setError] = useState<string | null>(null);
  useTauriEvent(onVoiceModel, setModel);
  const failed = (e: unknown) => setError(toApiError(e).message);
  // biome-ignore lint/correctness/useExhaustiveDependencies: asked once
  useEffect(() => {
    // It may be on its way since before this was shown.
    getVoiceModel().then((m) => setModel((newer) => newer ?? m), failed);
  }, []);

  if (error) return <ErrorBanner message={error} onDismiss={onDismiss} />;
  if (!model) return null;
  if (model.state === "ready")
    return (
      <div className="chat-note" role="status">
        <span>Voice typing is ready: hold Space and speak.</span>
        <button type="button" onClick={onDismiss}>
          OK
        </button>
      </div>
    );
  if (model.state === "downloading")
    return (
      <div className="chat-note" role="status">
        <span>
          Downloading the speech model…{" "}
          {Math.floor((model.done / model.total) * 100)}%
        </span>
        <button
          type="button"
          onClick={() => void cancelVoiceDownload().catch(failed)}
        >
          Cancel
        </button>
      </div>
    );
  return (
    <div className="chat-note">
      <span>
        {model.error && <b className="err-text">{model.error} </b>}
        Voice typing needs a speech model of {(model.total / 1e9).toFixed(1)}{" "}
        GB. Speech is recognised on this Mac.
      </span>
      <button
        type="button"
        className="primary"
        onClick={() => void downloadVoiceModel().catch(failed)}
      >
        Download
      </button>
      <button type="button" onClick={onDismiss}>
        Not now
      </button>
    </div>
  );
}
