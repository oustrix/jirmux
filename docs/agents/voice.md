# Voice typing

Read before changing `src-tauri/src/voice`, `scripts/whisper.sh`, or voice typing in `src`.

## Layout

- `src-tauri/src/voice`: voice typing: `mic` records with AVFoundation, `model` downloads Whisper's model, `Programs` runs the bundled speech detector and `whisper-cli`

## How it works

- Voice typing: `useHoldSpace` (a space is typed at once and taken back after 0.4 s of holding), `useVoice` (one recording of one composer; an answer that comes after it was cancelled is dropped), `voice.ts` (pure: putting the text in), `VoiceNote` (errors, the model's download). Leaving the chat cancels; the text is never sent by itself

## Rules

- Speech never leaves the computer: recordings live in a folder of the running jirmux in `~/.jirmux/voice` (`0700`, files `0600`) until they are recognised or cancelled or jirmux quits, and what a crash left is deleted at the next start; what another running jirmux has (`tauri dev`) is locked with `flock` and left alone, its unfinished download too. Only the model is downloaded (Hugging Face, checked by SHA-256, on the user's click) into `~/.jirmux/models`
- `scripts/whisper.sh` builds `src-tauri/whisper` (whisper.cpp pinned by commit; `tauri build` runs it, `bundle.macOS.files` puts it into the app). `cargo test`, clippy and `tauri dev` work without it; voice typing in `tauri dev` needs it run once. The detector only decides whether there was speech: Whisper makes words up out of silence, but understands a recording cut by the detector worse
