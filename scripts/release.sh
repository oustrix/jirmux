#!/usr/bin/env bash
# Использование: scripts/release.sh X.Y.Z
# Поднимает версию, коммитит, ставит тег vX.Y.Z. Ничего не пушит.
set -euo pipefail

ver="${1:-}"
if [[ ! "$ver" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "usage: $0 X.Y.Z" >&2
  exit 1
fi

cd "$(git rev-parse --show-toplevel)"
export PATH="$HOME/.cargo/bin:$PATH"

if [[ -n "$(git status --porcelain)" ]]; then
  echo "working tree is dirty" >&2
  exit 1
fi
if [[ "$(git branch --show-current)" != "main" ]]; then
  echo "must be on branch main" >&2
  exit 1
fi
if git rev-parse -q --verify "refs/tags/v$ver" >/dev/null; then
  echo "tag v$ver already exists" >&2
  exit 1
fi

# tauri.conf.json
awk -v v="$ver" '!done && /^  "version": *"/ { print "  \"version\": \"" v "\","; done = 1; next } { print }' \
  src-tauri/tauri.conf.json > src-tauri/tauri.conf.json.new
mv src-tauri/tauri.conf.json.new src-tauri/tauri.conf.json
# Cargo.toml: первая строка version внутри [package]
awk -v v="$ver" '
  /^\[/ { inpkg = ($0 == "[package]") }
  inpkg && !done && /^version *=/ { print "version = \"" v "\""; done = 1; next }
  { print }
' src-tauri/Cargo.toml > src-tauri/Cargo.toml.new
mv src-tauri/Cargo.toml.new src-tauri/Cargo.toml
# package.json + package-lock.json
npm version "$ver" --no-git-tag-version >/dev/null
# Cargo.lock
(cd src-tauri && cargo update -p jirmux --offline)

git add src-tauri/tauri.conf.json src-tauri/Cargo.toml src-tauri/Cargo.lock package.json package-lock.json
git commit -m "release v$ver"
git tag -a "v$ver" -m "v$ver"

echo
echo "Готово. Отправьте вручную:"
echo "  git push origin main && git push origin v$ver"
