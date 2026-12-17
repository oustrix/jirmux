# jirmux — заметки для агентов

Десктоп-приложение для macOS (Tauri 2): канбан задач активного спринта Jira, у каждой задачи свои git worktree и сессии Claude Code в них.

## Команды

- `export PATH="$HOME/.cargo/bin:$PATH"`: в неинтерактивных шеллах cargo может не оказаться в PATH
- `npm run check`: все проверки разом, как в CI; перед коммитом должен проходить чисто
- `npm test`: фронтенд-тесты (vitest + jsdom)
- `npm run lint` / `npm run format`: Biome (линт и форматирование фронтенда); `src/bindings` и `src-tauri` он не трогает
- `npm run build`: проверка типов и сборка фронтенда
- `npm run check:rust`: бэкенд (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`)
- `npm run tauri dev`: запуск в окне, `npm run tauri build` собирает `src-tauri/target/release/bundle/macos/jirmux.app`

## Инструменты
- Версии Rust и Node зафиксированы в `rust-toolchain.toml` и `.nvmrc`
- `.claude/settings.json`: хук после Edit/Write форматирует файл (`rustfmt` для `.rs`, Biome для фронтенда) и разрешения на команды проверок

## Устройство

- `src-tauri/src`: `config` (конфиг, Keychain, `home_dir`, `augmented_path`, `lock`), `jira` (только чтение, доска и детали задачи), `description` (очистка HTML описания из Jira через `ammonia`), `sessions` (индекс `~/.claude/projects`), `code_index` (проверка codebase-memory-mcp и индекса репозиториев корня), `worktree`, `launch` (запуск через `rex run`), `analysis` (анализ задачи через headless `claude -p`, файлы `~/.jirmux/analysis/<KEY>.{md,json,log}`; вкладка Analysis, события `analysis-progress` (состояние задачи) и `analysis-queue` (очередь сдвинулась)), `commands` (тонкие Tauri-команды, логика вынесена в обычные функции)
- `src`: `api.ts` — единственное место, где вызывается `invoke`; ошибки приходят как `ApiError {code, message, detail?}`, коды: `not_configured`, `plan_changed`, `auth`, `tls`, `reserved_var` (в `detail` имя переменной), `error`
- DTO сериализуются в snake_case; TS-типы для них генерирует ts-rs (`#[derive(TS)] #[ts(export)]`) в `src/bindings` при `cargo test`, руками их не писать и не править; новые DTO тоже помечать `TS`, `i64`/`u64` — через `#[ts(type = "number")]`; аргументы команд в JS пишутся в camelCase
- Корень репозиториев один (`Config.repo_root`), значения по умолчанию нет
- Связь задачи и сессии определяется только по cwd внутри `~/.jirmux/worktrees/<KEY>/<repo>`; ветка называется ровно `<KEY>`

## Запреты

- Jira только на чтение: `GET /rest/api/2/search`, `/rest/api/2/field` и картинки из описания задачи с хоста Jira (`JiraClient::render_description`)
- В продакшен-коде из git только `worktree list --porcelain`, `worktree add`, `rev-parse`, `show-ref`, `symbolic-ref`; в тестовых фикстурах можно любые команды
- Конфиги Claude Code (`~/.claude.json`, `~/.claude/settings.json`, `~/.claude/skills`, `~/.claude/agents`) только читаются (из `~/.claude.json` собирается `--mcp-config` для анализа: временный файл `0600`, удаляется после запуска); из `codebase-memory-mcp` только `--version`, `daemon status`, `cli list_projects`, `cli index_repository`, всегда с `CBM_DISABLE_UPDATE_CHECK=1`; `install` jirmux не запускает
- Анализ (headless `claude -p`) только читает. Граница безопасности: всё, чего нет в белом списке `--allowedTools`, отклоняет `--permission-mode dontAsk`; `--disallowedTools` добавляет явные запреты (инструменты записи Jira/Confluence, инструменты записи codebase-memory-mcp, `Bash(git * --output*)`). Флаги `--no-session-persistence --strict-mcp-config --setting-sources "" --settings '{"disableAllHooks":true}'` (никакие настройки пользователя, проекта и локальные не расширяют права), `--tools` без Write/Edit; Bash только на шаге 2 и только `git -C <repo> {log,show,blame,diff,ls-files,rev-parse} *`, git агента не пишет `.git/index` чекаута пользователя: `GIT_OPTIONAL_LOCKS=0` не даёт `git status` брать `index.lock` и обновлять индекс, `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=diff.autoRefreshIndex GIT_CONFIG_VALUE_0=false` не даёт `git diff` его обновлять и перезаписывать (экспортируются после переменных пользователя); MCP (codebase-memory, Jira) только чтение. `claude` запускается по абсолютному пути, найденному как `rex` (`launch::find_claude`: `augmented_path()`, `~/.local/bin`, `~/.claude/local`, новейшая версия Node в `~/.nvm`), его каталог добавляется в начало PATH
- Результат анализа пишет только jirmux (`~/.jirmux/analysis`, каталог `0700`, файлы `0600`), агент файлы не создаёт; Jira по-прежнему только на чтение
- Токен хранится только в Keychain (service `jirmux`, account `jira-token`), никогда в файле
- Worktree создаётся только после подтверждения пользователя; бэкенд перепланирует и отказывает (`plan_changed`), если план не совпадает с подтверждённым
- Для git-подпроцессов и поиска `rex` использовать `config::augmented_path()`: при запуске из Finder PATH минимальный
- Строки в интерфейсе (и тексты ошибок бэкенда, которые в нём показываются) на английском
- CSP задана в `tauri.conf.json` (`app.security.csp`); внешние ресурсы во фронтенде не подключать
- Релизы и обновления: `tauri-plugin-updater`, endpoint `releases/latest/download/latest.json`, pubkey в `plugins.updater.pubkey`; релиз делает `scripts/release.sh X.Y.Z` (правит версии, коммит, тег, не пушит), сборку по тегу `v*` делает `.github/workflows/release.yml`; из фронтенда плагины вызываются только через `src/updater.ts` и `src/dialog.ts`
