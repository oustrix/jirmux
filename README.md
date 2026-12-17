# jirmux

Десктоп-приложение для macOS (Tauri 2): канбан-доска задач активного спринта Jira. Для каждой задачи создаётся git worktree и запускаются сессии Claude Code в нём (в новой вкладке Rex). Jira используется только на чтение.

## Требования

- Rust (через [rustup](https://rustup.rs))
- Node.js и npm
- Rex — CLI `rex` должен быть установлен (приложение ищет его по стандартным путям)
- Claude Code CLI (`claude`)

## Разработка и сборка

```sh
npm install
npm run tauri dev      # запуск в режиме разработки
npm run tauri build    # сборка .app
```

Готовое приложение: `src-tauri/target/release/bundle/macos/jirmux.app`.

Все проверки, как в CI: `npm run check` (Biome, `cargo fmt/clippy/test`, `npm test`, сборка фронтенда). Форматирование фронтенда: `npm run format`.

Версии Rust и Node зафиксированы в `rust-toolchain.toml` и `.nvmrc`. TS-типы DTO в `src/bindings` генерирует ts-rs из Rust-структур при `cargo test`: после изменения DTO запустите тесты и закоммитьте обновлённые файлы.

## Первый запуск

Откроется экран настроек: укажите URL Jira и персональный токен доступа (PAT). Токен хранится только в macOS Keychain (service `jirmux`, account `jira-token`), в файлы не записывается. Настройки можно открыть позже по Cmd+,. Доска обновляется автоматически каждые 10 секунд.

Если Jira отвечает ошибкой вроде `invalid peer certificate: UnknownIssuer`, её сертификат подписан корпоративным центром, которому macOS не доверяет. Лучше всего доверить его корневой сертификат в системе:

```
security add-trusted-cert -r trustRoot -p ssl -k ~/Library/Keychains/login.keychain-db <корневой-сертификат>.pem
```

Если это невозможно, в настройках есть галочка «Skip Jira TLS certificate verification». Она отключает проверку только для запросов jirmux к Jira, но делает соединение уязвимым к подмене.

## Где что лежит

- Конфиг: `~/Library/Application Support/jirmux/config.toml` (`jira_url`, `repo_root` — одна папка с репозиториями, по умолчанию не задана; старый список `repo_roots` при загрузке превращается в свой первый элемент)
- `status_order` в том же конфиге: порядок колонок доски внутри одной категории статусов Jira (To Do / In Progress / Done). Строки сравниваются с именем статуса без учёта регистра и как подстрока (`progress` подходит к `In Progress`); по умолчанию `["backlog", "to do", "open", "progress", "review", "test", "done"]`. Задаётся в Settings → Column order
- Таблица `[agent_env]` в том же конфиге: переменные окружения для запусков агента (новые и возобновлённые сессии), задаются в Settings; значения хранятся открытым текстом
- Таблица `[analysis]` в том же конфиге: анализ задач (headless `claude -p`, вкладка Analysis). Ключи и значения по умолчанию: `enabled = true` (автоматический анализ), `concurrency = 2` (прогонов одновременно), `select_model = "sonnet"` (модель шага выбора репозиториев), `select_max_turns = 20` и `select_timeout_min = 5` (ходы и таймаут в минутах шага выбора), `deep_max_turns = 200` и `deep_timeout_min = 45` (то же для глубокого анализа), `debounce_min = 10` (сколько минут правки задачи в To Do должны затихнуть перед повторным анализом), `jira_mcp_server = "atlassian"` (имя Jira MCP-сервера в `~/.claude.json`). Автоматический анализ включён по умолчанию, как только задан `repo_root`: новые задачи доски (кроме Done) анализируются сразу. Выключается строкой `enabled = false` в `[analysis]`; кнопка `Run` во вкладке работает и без него
- Анализ: `~/.jirmux/analysis/<KEY>.md` (результат), `<KEY>.json` (состояние), `<KEY>.log` (лог последнего прогона)
- Worktree: `~/.jirmux/worktrees/<KEY>/<repo>`, ветка называется ровно `<KEY>`

Показываются только сессии Claude Code, запущенные внутри этих worktree (по `cwd` сессии); сессии вне `~/.jirmux/worktrees` и сессии удалённых worktree не отображаются.

## Установка

1. Скачайте `jirmux.app.tar.gz` из [последнего релиза](https://github.com/oustrix/jirmux/releases/latest).
2. Распакуйте архив и переместите `jirmux.app` в `/Applications`.
3. Снимите карантин: `xattr -dr com.apple.quarantine /Applications/jirmux.app`.
4. Откройте приложение из Finder.

Приложение не нотаризовано, поэтому без шага 3 macOS откажется его запускать. Не запускайте его из «Загрузок»: macOS применяет App Translocation (приложение монтируется только для чтения), и самообновление в таком случае не работает.

## Релизы и обновления

Приложение само проверяет обновления в GitHub Releases `oustrix/jirmux` (при запуске и раз в 6 часов) и ставит их по кнопке в блоке «About» в настройках. Обновления подписаны ключом Tauri updater.

- Ключи уже созданы: `~/.tauri/jirmux.key` (приватный, не коммитить) и `~/.tauri/jirmux.key.pub`. Чтобы создать заново: `npm run tauri signer generate -- -w ~/.tauri/jirmux.key`.
- Публичный ключ лежит в `src-tauri/tauri.conf.json`, поле `plugins.updater.pubkey`. При смене ключа его нужно обновить.
- В настройках репозитория GitHub (Settings, Secrets and variables, Actions) заведите два секрета: `TAURI_SIGNING_PRIVATE_KEY` (содержимое `~/.tauri/jirmux.key`) и `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (пароль ключа).
- Релиз: на ветке `main` с чистым деревом выполните `scripts/release.sh X.Y.Z`. Скрипт поднимает версию в `tauri.conf.json`, `package.json` (и lock-файле), `Cargo.toml` (и `Cargo.lock`), коммитит `release vX.Y.Z` и ставит тег `vX.Y.Z`. Он ничего не пушит; затем выполните `git push origin main && git push origin vX.Y.Z`.
- Что делает CI: `.github/workflows/ci.yml` на push в `main` и на pull request гоняет Biome (`npm run lint`), `npm test`, `npm run build`, `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, проверку, что `src/bindings` закоммичены, и аудит зависимостей (`cargo audit`, `npm audit`). Dependabot раз в неделю присылает PR с обновлениями. `.github/workflows/release.yml` на тег `v*` собирает подписанное `.app` и публикует релиз с `latest.json` и `.app.tar.gz.sig`.
- Обновления получают только сборки, в которые вшит настоящий публичный ключ: старые сборки без него обновиться не смогут.
- Репозиторий использует SHA-256 (`git rev-parse --show-object-format`), поэтому GitHub должен принимать SHA-256 репозитории, иначе push и Actions работать не будут.
- Локальный `npm run tauri build` работает без секретов (`createUpdaterArtifacts` выключен); CI включает его через `--config`.
