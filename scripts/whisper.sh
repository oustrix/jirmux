#!/usr/bin/env bash
# Builds what voice typing runs into src-tauri/whisper: whisper-cli, the speech
# detector and its model. Does nothing when they are there already.
set -euo pipefail

commit=96ec4d9823e9d0211944172da35f9f29134af990 # whisper.cpp v1.9.6
vad=ggml-silero-v5.1.2.bin
vad_sha=29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf
macos=11.0
stamp="$commit $vad_sha $macos"

cd "$(dirname "$0")/.."
out="$PWD/src-tauri/whisper"
if [[ "$(cat "$out/stamp" 2>/dev/null)" == "$stamp" ]]; then
  exit 0
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cmake="$(command -v cmake || true)"
if [[ -z "$cmake" ]]; then
  python3 -m venv "$work/venv"
  "$work/venv/bin/pip" -q --disable-pip-version-check install cmake
  cmake="$work/venv/bin/cmake"
fi

git init -q --object-format=sha1 "$work/src"
git -C "$work/src" fetch -q --depth 1 https://github.com/ggml-org/whisper.cpp "$commit"
git -C "$work/src" checkout -q --detach FETCH_HEAD

"$cmake" -S "$work/src" -B "$work/build" -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_OSX_DEPLOYMENT_TARGET="$macos" -DBUILD_SHARED_LIBS=OFF \
  -DGGML_NATIVE=OFF -DWHISPER_BUILD_TESTS=OFF -DWHISPER_BUILD_SERVER=OFF
"$cmake" --build "$work/build" -j "$(sysctl -n hw.ncpu)" \
  --target whisper-cli whisper-vad-speech-segments

curl -fsSL --retry 3 -o "$work/$vad" \
  "https://huggingface.co/ggml-org/whisper-vad/resolve/main/$vad"
echo "$vad_sha  $work/$vad" | shasum -a 256 -c -

mkdir -p "$out"
rm -f "$out/stamp"
strip -x "$work/build/bin/whisper-cli" "$work/build/bin/whisper-vad-speech-segments"
cp "$work/build/bin/whisper-cli" "$work/build/bin/whisper-vad-speech-segments" "$out/"
cp "$work/$vad" "$out/silero.bin"
echo "$stamp" >"$out/stamp"
