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

Тесты: `npm test` и `cd src-tauri && cargo test`.

## Первый запуск

Откроется экран настроек: укажите URL Jira и персональный токен доступа (PAT). Токен хранится только в macOS Keychain (service `jirmux`, account `jira-token`), в файлы не записывается. Настройки можно открыть позже по шестерёнке на доске.

## Где что лежит

- Конфиг: `~/Library/Application Support/jirmux/config.toml` (`jira_url`, `repo_roots`; по умолчанию `repo_roots = ["~/go/alfa/iaas"]`)
- Worktree: `~/.jirmux/worktrees/<KEY>/<repo>`, ветка называется ровно `<KEY>`

Показываются только сессии Claude Code, запущенные внутри этих worktree (по `cwd` сессии); сессии вне `~/.jirmux/worktrees` и сессии удалённых worktree не отображаются.
