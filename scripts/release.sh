#!/usr/bin/env bash
# Usage: scripts/release.sh X.Y.Z
# Bumps the version, commits, tags vX.Y.Z. Pushes nothing.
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

cur="$(sed -n 's/^  "version": *"\([0-9.]*\)".*/\1/p' src-tauri/tauri.conf.json | head -n1)"
if [[ ! "$cur" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "cannot read current version from src-tauri/tauri.conf.json" >&2
  exit 1
fi
IFS=. read -r c1 c2 c3 <<<"$cur"
IFS=. read -r n1 n2 n3 <<<"$ver"
if (( 10#$n1 < 10#$c1 || (10#$n1 == 10#$c1 && (10#$n2 < 10#$c2 || (10#$n2 == 10#$c2 && 10#$n3 <= 10#$c3))) )); then
  echo "version $ver must be greater than current $cur" >&2
  exit 1
fi

# on any error after the first edit, roll everything back: the version files and, if already
# created, the release commit; the trap is removed only after a successful tag
files=(src-tauri/tauri.conf.json package.json package-lock.json src-tauri/Cargo.toml src-tauri/Cargo.lock)
start="$(git rev-parse HEAD)"
rollback() {
  trap - ERR EXIT
  echo "error: rolling back release v$ver" >&2
  rm -f src-tauri/tauri.conf.json.new src-tauri/Cargo.toml.new
  git tag -d "v$ver" >/dev/null 2>&1 || true
  if [[ "$(git rev-parse HEAD)" != "$start" ]]; then
    git reset -q --soft "$start"
  fi
  git reset -q -- "${files[@]}" 2>/dev/null || true
  git checkout -- "${files[@]}"
}
trap rollback ERR EXIT

# tauri.conf.json
awk -v v="$ver" '!done && /^  "version": *"/ { print "  \"version\": \"" v "\","; done = 1; next } { print }' \
  src-tauri/tauri.conf.json > src-tauri/tauri.conf.json.new
mv src-tauri/tauri.conf.json.new src-tauri/tauri.conf.json
# Cargo.toml: the first version line inside [package]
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
trap - ERR EXIT

echo
echo "Done. Push manually:"
echo "  git push origin main && git push origin v$ver"
