# Voice typing

**Why:** a message to an agent is quicker to say than to type. Claude Code's own `/voice` recognises Russian with English developer terms poorly (the user's words) and is not offered outside its terminal.

**Decided by the user:** Whisper, on the device, the model `large-v3`. Everything marked (call) is a proposal.

**Approaches**
- `whisper-cli` as a separate program inside `jirmux.app` (recommended to the user, who raised no objection): a crash in it cannot take the chats down, its 2.2 GB of memory are free again after each answer. Costs one more file to build and sign.
- Whisper as a library in jirmux's process: a crash ends the whole app with its chats.
- Whisper from Homebrew: an outside dependency, right after Rex was removed.

**Behaviour** (call)
- Holding Space in the message field records, letting it go stops (the user's decision). A short press types a space as always; after 0.4 s of holding, the field goes back to what it was before the press (a replaced selection too) and the recording starts. Another key pressed before that means ordinary typing. Key repeats of the held Space type nothing. Losing the focus or the window while holding cancels.
- A microphone button for long messages: one press starts, the next one stops.
- While recording: a red dot, the time, "Cancel". Escape cancels too. Then "Recognising…". With the button, typing stays possible throughout.
- The text is put where the cursor is, with a space where needed. It is never sent by itself; sending while recording is not possible.
- One recording at a time in the whole app. Leaving the chat cancels it. It stops by itself after 5 minutes and is recognised.
- No speech: "No speech heard", the message is untouched.
- First use: "Voice typing needs a model, 1.1 GB. Download?", then progress and cancel. Checked by SHA-256, kept in `~/.jirmux/models`; an unfinished download is never used.
- Clear errors: no access to the microphone (with a button to System Settings), no microphone, no network for the download, recognition failed.

**How**
- The backend records (AVFoundation, 16 kHz mono WAV) into a `0600` temporary file, deleted after recognition, cancelling or a failure, and at the next start if jirmux died. Sound never leaves the computer; only the model is downloaded, from Hugging Face.
- First the speech detector (Silero, 0.9 MB, bundled) tells whether there was speech; Whisper then gets the whole recording. The detector must not cut it: that made recognition worse.
- `-l ru --carry-initial-prompt --prompt …`: a Russian sentence with common terms, then the task's key, repositories and branches. The hints are kept short: Whisper reads only about 224 tokens of them.
- whisper.cpp is pinned to the commit of v1.9.6 and built by a script, in the release workflow and locally, for the macOS version jirmux supports.
- The bundle gets `NSMicrophoneUsageDescription` and the entitlement `com.apple.security.device.audio-input`: jirmux is signed with the hardened runtime.

**Checked on 2026-12-23** (M5 Pro, `ggml-large-v3-q5_0.bin`)
- 12 s of speech take 1.3 s, 98 s take 6 s, the loading of the model included.
- Five seconds of silence give "Продолжение следует..."; with the detector, nothing.
- Seven recordings of the user: mostly right. Still wrong: "release ветку" → "врели светку", "Helm чарте" → "Helm Charter", `useKept` → "use-kept", and a task's key, which was not among the hints.

**To check first while building**
- The access to the microphone in a built, ad hoc signed app, and whether macOS asks again after each update. If it does, it is a known gap.
- `tauri dev` and the CI jobs without the built program.

**Not now:** text while speaking, other languages, a choice of models, the user's own list of words, names from the code as hints.
