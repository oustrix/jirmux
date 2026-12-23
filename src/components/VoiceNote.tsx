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
  useEffect(() => {
    // It may be on its way since before this was shown.
    getVoiceModel().then(
      (m) => setModel((newer) => newer ?? m),
      (e) => setError(toApiError(e).message),
    );
  }, []);

  if (model?.state === "ready")
    return (
      <div className="chat-note" role="status">
        <span>Voice typing is ready: hold Space and speak.</span>
        <button type="button" onClick={onDismiss}>
          OK
        </button>
      </div>
    );
  if (model?.state === "downloading") {
    const pct = Math.floor((model.done / model.total) * 100);
    return (
      <div className="chat-note" role="status">
        <span>Downloading the speech model… {pct}%</span>
        <button
          type="button"
          onClick={() => void cancelVoiceDownload().catch(() => {})}
        >
          Cancel
        </button>
      </div>
    );
  }
  if (!model && !error) return null;
  const size = model && ` of ${(model.total / 1e9).toFixed(1)} GB`;
  const download = () => {
    setError(null);
    downloadVoiceModel().catch((e) => setError(toApiError(e).message));
  };
  return (
    <div className="chat-note">
      <span>
        {error && <b className="err-text">{error} </b>}
        Voice typing needs a speech model{size}. Speech is recognised on this
        Mac.
      </span>
      <button type="button" className="primary" onClick={download}>
        Download
      </button>
      <button type="button" onClick={onDismiss}>
        Not now
      </button>
    </div>
  );
}
