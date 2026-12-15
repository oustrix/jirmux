# jirmux — заметки для агентов

Десктоп-приложение для macOS (Tauri 2): канбан задач активного спринта Jira, у каждой задачи свои git worktree и сессии Claude Code в них.
Спека: `docs/superpowers/specs/2026-12-14-jirmux-design.md`. План: `docs/superpowers/plans/2026-12-14-jirmux.md`.

## Команды
- `export PATH="$HOME/.cargo/bin:$PATH"`: в неинтерактивных шеллах cargo может не оказаться в PATH
- `npm test`: фронтенд-тесты (vitest + jsdom)
- `npm run build`: проверка типов и сборка фронтенда
- `cd src-tauri && cargo test && cargo clippy -- -D warnings && cargo fmt --check`: бэкенд; перед коммитом всё должно проходить чисто
- `npm run tauri dev`: запуск в окне, `npm run tauri build` собирает `src-tauri/target/release/bundle/macos/jirmux.app`

## Устройство
- `src-tauri/src`: `config` (конфиг, Keychain, `home_dir`, `augmented_path`, `lock`), `jira` (только чтение), `sessions` (индекс `~/.claude/projects`), `worktree`, `launch` (запуск через `rex run`), `commands` (тонкие Tauri-команды, логика вынесена в обычные функции)
- `src`: `api.ts` — единственное место, где вызывается `invoke`; ошибки приходят как `ApiError {code, message}`, коды: `not_configured`, `plan_changed`, `error`
- DTO сериализуются в snake_case, TS-типы повторяют их один в один; аргументы команд в JS пишутся в camelCase
- Связь задачи и сессии определяется только по cwd внутри `~/.jirmux/worktrees/<KEY>/<repo>`; ветка называется ровно `<KEY>`

## Запреты
- Jira только на чтение: `GET /rest/api/2/search` и `/rest/api/2/field`
- В продакшен-коде из git только `worktree list --porcelain`, `worktree add`, `rev-parse`, `show-ref`, `symbolic-ref`; в тестовых фикстурах можно любые команды
- Токен хранится только в Keychain (service `jirmux`, account `jira-token`), никогда в файле
- Worktree создаётся только после подтверждения пользователя; бэкенд перепланирует и отказывает (`plan_changed`), если план не совпадает с подтверждённым
- Для git-подпроцессов и поиска `rex` использовать `config::augmented_path()`: при запуске из Finder PATH минимальный
- Строки в интерфейсе на русском
- Релизы и обновления: `tauri-plugin-updater`, endpoint `releases/latest/download/latest.json`, pubkey в `plugins.updater.pubkey`; релиз делает `scripts/release.sh X.Y.Z` (правит версии, коммит, тег, не пушит), сборку по тегу `v*` делает `.github/workflows/release.yml`; из фронтенда плагины вызываются только через `src/updater.ts`
