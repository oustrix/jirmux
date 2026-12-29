# Один корень репозиториев и проверка индекса кода — дизайн

## Зачем

Готовим почву для автоматической аналитики задач спринта: её делает headless-агент, а чтобы он не тонул в десятках больших репозиториев, ему нужен граф кода от codebase-memory-mcp. jirmux рекомендует этот инструмент и в Settings показывает, готов ли он: установлен ли, подключён ли к Claude Code и проиндексированы ли репозитории выбранного корня. Сама аналитика (headless-запуск, таб в задаче) — отдельный дизайн.

## Цели и не-цели

- Цель: ровно один корень репозиториев вместо списка.
- Цель: в разделе Repositories, прямо под выбором корня, статус codebase-memory-mcp по пунктам и кнопка, индексирующая непроиндексированные репозитории корня.
- Не цель: устанавливать или настраивать codebase-memory-mcp из jirmux. `install` правит глобальные конфиги Claude Code и других агентов, это делает пользователь сам по подсказке.
- Не цель: переиндексация уже проиндексированных репозиториев и выбор ветки для индекса.
- Анти-цель: сломать существующие конфиги. Конфиг с `repo_roots = [...]` загружается без потерь первого корня.
- Анти-цель: блокировать работу jirmux, если инструмента нет. Проверка только информирует.

## Подходы

1. **Проверка на бэкенде: чтение файлов Claude Code плюс `codebase-memory-mcp cli --json`** (выбран). Детерминированно и быстро, сопоставление репозиториев идёт по `root_path` из `list_projects`.
2. Спрашивать у самого агента (`claude -p "проверь…"`). Медленно, дорого и недетерминированно.
3. Только проверка бинарника. Дёшево, но не видно главного: подключён ли он к агенту и есть ли индекс.

## Дизайн

### Один корень
- `Config.repo_root: Option<PathBuf>` вместо `repo_roots: Vec<PathBuf>`. Значения по умолчанию нет: в новом конфиге корень не задан (сейчас по умолчанию стоит `~/go/work`, это убирается). При загрузке старый `repo_roots` (если `repo_root` нет) превращается в его первый элемент, пустой список даёт «не задан». При следующем сохранении пишется новый формат.
- `set_repo_roots` превращается в `set_repo_root(repoRoot: string)`, DTO `SettingsDto.repo_root: string | null`. `repos_for` передаёт в `worktree::list_repos` один корень, если он не задан — пустой список репозиториев.
- Корень не задан: в Repositories стоит «No folder selected» и кнопка `Choose…`, проверка индекса не запускается, вместо неё строка «Choose a repository root to check the code index». В Onboarding шаг «Where are your repositories?» остаётся как сейчас (с выбором одной папки, Skip оставляет корень незаданным).
- UI: `RepoRootsList` меняется на одну строку: путь (с тильдой) и кнопка `Change…`. Так же в Onboarding.

### Проверка индекса
- Новый модуль `code_index` и команда `code_index_status() -> CodeIndexStatus`:
  - `binary`: путь и версия (`--version`). Ищется через `config::augmented_path()`, запасной вариант `~/.local/bin/codebase-memory-mcp`. Все вызовы идут с `CBM_DISABLE_UPDATE_CHECK=1`.
  - `mcp`: есть ли `mcpServers["codebase-memory-mcp"]` в `~/.claude.json`.
  - `skill`: есть ли `~/.claude/skills/codebase-memory/SKILL.md`.
  - `agents`: есть ли `~/.claude/agents/codebase-memory.md`, `-scout.md`, `-auditor.md`.
  - `hooks`: есть ли в `~/.claude/settings.json` хуки с командой этого бинарника и аргументом `hook-augment` (как минимум на PreToolUse и SessionStart).
  - `daemon`: `daemon status`, запущен или нет.
  - `repos`: каждый git-репозиторий корня (через `worktree::list_repos`) сопоставлен с проектом из `cli --json list_projects` по `root_path`. Результат — список `{name, indexed, branch}`. Ветка из индекса и текущая ветка нужны, чтобы показать «indexed on a feature branch».
- Если бинарника нет, остальные пункты не проверяются.
- Команда `code_index_repos(names)` запускает `cli index_repository` по очереди для указанных репозиториев корня и шлёт прогресс событием. Повторный запуск во время индексации отклоняется.
- Конфиги Claude Code только читаются, ничего не меняется.

### UI (раздел Repositories)
```
Repository root     ~/go/work              Change…  ✓
Code index          ⚠ 25 of 28 repositories indexed
  ✓ codebase-memory-mcp 0.13.0
  ✓ MCP server registered in Claude Code
  ✓ Skill and agents
  ✓ Hooks
  ✓ Daemon running
  ⚠ Not indexed: foo-api, bar-api, ansible-x   [Index missing]
  ⓘ 6 indexed on a feature branch, not the default one
```
- Проверка запускается при открытии раздела и после смены корня.
- Нет бинарника: одна строка «codebase-memory-mcp is not installed», ссылка на установку и копируемая команда. Нет MCP, скилла, агентов или хуков: подсказка с командой `codebase-memory-mcp install`. Демон не запущен: команда `codebase-memory-mcp daemon start`.
- Ветка — только информация, не ошибка.
- Аналитика (следующий дизайн) без индекса не блокируется, но помечается «analysed without code index».

### AGENTS.md
Дописать: jirmux читает `~/.claude.json`, `~/.claude/settings.json`, `~/.claude/skills`, `~/.claude/agents` только на чтение. Из `codebase-memory-mcp` разрешены только `--version`, `daemon status`, `cli list_projects` и `cli index_repository`, всегда с `CBM_DISABLE_UPDATE_CHECK=1`.

## Оставлено исполнителю
Точная разметка и стили, тексты подсказок, ссылка на установку, способ отображения прогресса индексации, формат события прогресса, таймауты на вызовы CLI.
