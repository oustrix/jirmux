#!/bin/sh
# PostToolUse(Write|Edit): форматирует изменённый файл тем же инструментом, что проверяет CI.
f="$(jq -r '.tool_response.filePath // .tool_input.file_path // empty')"
[ -n "$f" ] && [ -f "$f" ] || exit 0
cd "${CLAUDE_PROJECT_DIR:-.}" || exit 0
export PATH="$HOME/.cargo/bin:$PATH"
case "$f" in
  *.rs) rustfmt --edition 2024 "$f" >/dev/null 2>&1 ;;
  *.ts|*.tsx|*.js|*.json|*.css)
    ./node_modules/.bin/biome check --write --no-errors-on-unmatched --files-ignore-unknown=true "$f" >/dev/null 2>&1 ;;
esac
exit 0
