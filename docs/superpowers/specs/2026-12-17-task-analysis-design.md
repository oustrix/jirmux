# Автоматическая аналитика задач спринта — дизайн

## Зачем

Для каждой задачи активного спринта (доска jirmux: `assignee = currentUser() AND sprint in openSprints()`) headless-агент заранее разбирает, что и где придётся менять, и сохраняет результат. Читают его двое:

- пользователь — во втором табе экрана задачи (`TaskView`), чтобы понять задачу до начала работы;
- агент Claude Code, которого пользователь запускает в worktree задачи, — как стартовый контекст.

Подготовка уже сделана в 0.3.0: один корень репозиториев (`Config.repo_root`) и проверка/индексация codebase-memory-mcp (`src-tauri/src/code_index.rs`, Settings → Repositories → Code index).

## Цели

- Аналитика запускается сама: для новой задачи на доске и после правок задачи (с условиями ниже); есть ручной `Re-run`.
- Агент не тонет в десятках репозиториев: воронка «выбор 1–3 репозиториев → глубокий разбор только по ним».
- Фиксированный шаблон результата: затронутые репозитории → точки изменения (`file:line`) → план → риски → открытые вопросы → уверенность.
- В результате честно записано, на каком коде он сделан: репозиторий, ветка, коммит, был ли индекс.
- Агент в новой сессии worktree узнаёт о файле аналитики и о том, насколько он свеж.

## Не цели

- Аналитика по ветке по умолчанию или по worktree задачи. Анализируется то, что выгружено в основном checkout (решение пользователя, вариант 1).
- Денежный бюджет: у пользователя подписка, `--max-budget-usd` не используется, доллары не показываются.
- Редактирование аналитики в UI, история версий аналитики.
- Автоматическая переиндексация codebase-memory-mcp.
- Confluence как источник (можно добавить позже тем же механизмом).

## Анти-цели

- Любая запись: в Jira, в репозитории, в индекс, в конфиги Claude Code. Агент только читает; файл результата пишет jirmux.
- Аналитика блокируется из-за отсутствия индекса или Jira-MCP. Без них она идёт и помечается.
- Прогоны засоряют историю сессий Claude Code (`~/.claude/projects`) или попадают в индекс сессий jirmux.
- Агент в worktree принимает `file:line` устаревшей или чужой ветки за точный адрес без предупреждения.
- Тормоза доски: опрос доски не начинает тянуть описания всех задач.

## Ограничения

- `AGENTS.md`: Jira только на чтение (`GET /rest/api/2/search`, `/rest/api/2/field`, картинки описания); из git в продакшене только `worktree list --porcelain`, `worktree add`, `rev-parse`, `show-ref`, `symbolic-ref`; `git fetch` нельзя; конфиги Claude Code только читаются; из `codebase-memory-mcp` CLI — только перечисленные команды; git-подпроцессы и поиск бинарников через `config::augmented_path()`; строки интерфейса на английском; DTO через ts-rs.
- Ограничения выше касаются кода jirmux. Команды, которые выполняет сам headless-агент, задаются отдельным белым списком (ниже) и тоже записываются в `AGENTS.md`.
- `claude` 2.1.351 (проверено): есть `--tools`, `--allowedTools`, `--disallowedTools`, `--strict-mcp-config`, `--mcp-config`, `--json-schema`, `--output-format stream-json`, `--no-session-persistence`; `--max-turns` в справке нет, но работает. Без закрытого stdin `claude -p` ждёт его 3 с — запускать с `stdin = null`.
- В режиме `-p` всё, чего нет в `--allowedTools`, отклоняется (проверено: `git log` вне списка получил отказ).
- `repo_root` — не git-репозиторий, поэтому агенту нужен `git -C <repo> …`. Проверено: `Bash(git log:*)` не пропускает ни `git -C <repo> log`, ни `cd <repo> && git log`; правило `Bash(git -C <repo> log *)` пропускает ровно `git -C <repo> log …`, а `status` и составные команды с неразрешённой частью отклоняются.
- `--settings '{"disableAllHooks":true}'` выключает хуки пользователя в прогоне (проверено, MCP при этом подключаются).
- Процесс `claude -p` с Jira-MCP однажды не завершался минуты после события `result`; без Jira-MCP выходил за секунды. Завершение прогона определяется по событию `result`, после него и по таймауту процесс убивается вместе с группой.

## Подходы

1. **Два запуска `claude -p`, оркестрирует jirmux (выбран).** Шаг 1 (Sonnet, `--json-schema`) возвращает репозитории и строки поиска; jirmux проверяет репозитории, считает ветку, `HEAD` и наличие индекса; шаг 2 (модель по умолчанию, `stream-json`) делает разбор и выдаёт markdown. Воронка гарантирована кодом, метаданные вычислены, а не написаны агентом, прогресс виден по этапам. Цена — больше кода в Rust и два старта процесса.
2. Один запуск, воронка описана в промпте. Проще, но ничто не удерживает агента в 1–3 репозиториях, шапка с коммитами не подтверждена, прогресс — одно состояние.
3. Шаг 1 без LLM (эвристики jirmux + поиск по графу через CLI). Отклонён: `AGENTS.md` разрешает из CLI только `list_projects`/`index_repository`, а по русскому тексту задачи эвристика выбирает плохо.

## Устройство

### Когда запускается (решено с пользователем)

- **Новая задача на доске без аналитики** — запуск сразу, если её статус не в категории Done (`status_category != "done"`).
- **Правка summary или description.** Хэш считается по summary и исходному тексту description.
  - Задача в категории To Do (`status_category == "new"`): автоматический перезапуск, когда хэш не меняется 10 минут (серия правок схлопывается в один прогон).
  - Задача In Progress и дальше: аналитика помечается `outdated`, перезапуск только кнопкой `Re-run`.
- **`Re-run`** в табе — всегда доступна (в том числе для Done). Во время прогона — `Cancel`; `Re-run` во время прогона отменяет текущий и ставит новый. Задачу, отменённую пользователем, снова запускает только ручной `Run`/`Re-run`: ни правка в To Do, ни повтор при старте её не ставят (правка лишь помечает прежний результат `outdated`).
- **Очередь:** не больше 2 прогонов параллельно (число в конфиге). Автоматические и ручные запуски идут в одну очередь, ручной — в её начало. Когда автоматическая аналитика выключена, ручной запуск стартует только сам: автоматические записи (в том числе восстановленные при рестарте) ждут, пока её не включат.
- **Рестарт приложения:** прогоны, которые были в очереди или шли, ставятся в очередь заново.
- **Задача ушла с доски** (спринт закрыт, переназначена): её прогон в очереди снимается, идущий отменяется, файлы аналитики остаются.
- **Обнаружение правок без тяжёлой доски:** в запрос доски добавляется только поле `updated`. Когда `updated` задачи изменился (или аналитики нет), jirmux отдельным запросом `GET /rest/api/2/search?jql=key=<KEY>` берёт summary и исходный description и сравнивает хэш. Планировщик живёт в бэкенде и получает доску из команды `get_board` (её фронтенд опрашивает раз в 10 с); отдельного опроса Jira он не заводит.

### Воронка

**Сбор контекста (jirmux, без LLM):**
- Jira: summary, description (исходный текст), тип, статус, эпик (ключ и summary), связанные задачи (`issuelinks`: тип связи, ключ, summary), задачи того же эпика (JQL `"Epic Link" = <EPIC>`, только ключ и summary). Всё через `GET /rest/api/2/search`.
- Сигналы истории jirmux:
  - прошлые worktree самой задачи и связанных/эпиковых задач: имена репозиториев из `~/.jirmux/worktrees/<KEY>/<repo>`;
  - ветки `<KEY>` связанных и эпиковых задач в репозиториях корня: один `git show-ref refs/heads/<K1> refs/heads/<K2> …` на репозиторий, параллельно.
- Репозитории корня (`worktree::list_repos`) и для каждого: проиндексирован ли он (`code_index`: `list_projects`), имя проекта в индексе, ветка индекса.

**Шаг 1 — выбор репозиториев.** `claude -p --model sonnet --json-schema <schema> --max-turns 20`, таймаут 5 мин. Git агенту на этом шаге не нужен (Bash не даётся). На вход: контекст выше и список репозиториев корня с отметками истории и индекса. На выходе JSON: `{repos: [{name, why}] (1..3), search_terms: [string], notes: string}`. jirmux отбрасывает имена, которых нет в корне; если не осталось ни одного — прогон падает с понятной ошибкой.

**Между шагами (jirmux):** для каждого выбранного репозитория — текущая ветка (`symbolic-ref --short HEAD`, на detached HEAD — `detached`), `HEAD` (`rev-parse HEAD`), ветка по умолчанию (`worktree::default_branch`), проиндексирован ли, имя проекта в индексе и ветка, на которой построен индекс (`indexed_branch` из `code_index`).
- Если ветка индекса не совпадает с выгруженной, репозиторий считается проиндексированным, но помечается «index built on X, checkout on Y»; в промпте шага 2 агенту сказано, что граф этого репозитория может расходиться с файлами, и каждую точку изменения подтверждать через Read/Grep. (Решение исполнителя-дизайнера.)

**Шаг 2 — разбор.** `claude -p --output-format stream-json --verbose --max-turns 200`, модель по умолчанию пользователя, таймаут 45 мин. На вход: Jira-контекст, выбранные репозитории с путями, веткой, коммитом и именем проекта в индексе, строки поиска и заметки шага 1, шаблон результата, правила (только чтение, `file:line` относительно корня репозитория, честная уверенность). На выходе — markdown по шаблону в финальном сообщении (`result`).

### Права агента (оба шага)

- cwd: `Config.repo_root`; `stdin` закрыт; `--no-session-persistence`; `--settings '{"disableAllHooks":true}'`; `--permission-mode dontAsk`; `--setting-sources ""` (никакие настройки — пользовательские, проекта, локальные — не расширяют права агента).
- `git grep` и `git branch` не разрешаются: `git grep -O<cmd>` запускает произвольную команду, `git branch <name>` создаёт ветку (проверено ревью). Корень репозиториев не попадает в `~/.jirmux/worktrees`, поэтому прогоны и так не свяжутся с задачами в индексе сессий, а с этим флагом их нет и в истории Claude Code.
- Встроенные инструменты: шаг 1 — `--tools Read,Grep,Glob`, шаг 2 — `--tools Read,Grep,Glob,Bash`.
- `--allowedTools`:
  - `Read`, `Grep`, `Glob`;
  - Bash (только шаг 2) — только git на чтение и только в выбранных репозиториях: для каждого выбранного репозитория `<r>` и каждой команды из `log`, `show`, `blame`, `diff`, `ls-files`, `rev-parse` правило `Bash(git -C <r> <cmd> *)`. Имя репозитория подставляет jirmux (имена без пробелов: `list_repos` берёт имена каталогов; репозиторий с пробелом или `*` в имени из Bash-правил исключается). Широкое `Bash(git -C *)` не используется: под него попадает `git -C x push`;
  - codebase-memory-mcp: `search_graph`, `trace_path`, `get_code_snippet`, `search_code`, `get_architecture`, `query_graph`, `list_projects`, `index_status`, `get_file_outline`;
  - Jira-MCP (решение пользователя): только чтение — `jira_get_issue`, `jira_search`, `jira_get_issue_development_info`, `jira_get_issues_development_info`, `jira_get_link_types`, `jira_get_project_epic_hierarchy`.
- `--disallowedTools`: все инструменты записи Jira и Confluence (`jira_create_*`, `jira_update_*`, `jira_add_*`, `jira_transition_issue`, `jira_delete_issue`, `confluence_create_*` и т. д. — полный список в коде), `index_repository`, `delete_project`, `manage_adr`, `ingest_traces`, а также `Bash(git * --output*)` (`git log/diff --output=<file>` пишет файл). Запрет сильнее любого разрешения из `settings.json` пользователя.
- MCP: `--strict-mcp-config --mcp-config <файл>`. Файл jirmux собирает из `~/.claude.json` (`mcpServers`, только чтение): запись `codebase-memory-mcp` (в `env` добавляется `CBM_DISABLE_UPDATE_CHECK=1`) и Jira-сервер. Jira-сервер ищется по имени `atlassian` (имя настраивается в конфиге). Нет записи — сервер не подключается, аналитика идёт без него. Файл пишется во временный каталог с правами `0600` и удаляется после прогона: записи могут содержать секреты в `env`.
- Хуки пользователя выключены (`disableAllHooks`): у пользователя `SessionStart` регистрирует сессию в Rex, `PostToolUse`/`Stop` переключают индикатор agterm, а `hook-augment` codebase-memory-mcp не обязателен — промпт сам велит пользоваться графом. После тестовых прогонов из `repo_root` список проектов индекса не изменился (28), то есть MCP-сервер в такой сессии корень не индексирует.
- Переменные из `Config.agent_env` передаются в окружение процесса; `PATH` — `config::augmented_path()`.

### Результат и хранение

- `~/.jirmux/analysis/<KEY>.md` — markdown для человека и агента.
- `~/.jirmux/analysis/<KEY>.json` — состояние: `status` (`queued|running|done|failed|cancelled`), `stage`, хэш и `updated` задачи на момент запуска, `outdated`, время начала и конца, ходы, токены (вход/выход), ошибка, и метаданные по репозиториям (`name, branch, head, default_branch, indexed, index_project, indexed_branch`), выбор шага 1.
- `~/.jirmux/analysis/<KEY>.log` — сырой `stream-json` последнего прогона для отладки (перезаписывается).
- Файлы пишутся атомарно (временный файл + rename). `.md` прошлого успешного прогона остаётся на месте, пока новый не закончится успешно.

Шапку `.md` пишет jirmux, тело — агент:

```markdown
# PROJ-104 — analysis

- Analysed: 2026-12-17 14:02 · 37 turns · 12m · 1.2M in / 18k out tokens
- Task hash: 3f2a…
- billing-integration-api @ master 1a2b3c4 · code index ✓
- billing-storage-api @ feature/PROJ-103 9f8e7d6 (not the default branch master) · no code index

## Affected repositories
## Change points
## Plan
## Risks
## Open questions
## Confidence
```

Заголовки разделов фиксированы и на английском; текст внутри агент пишет на языке задачи.

### Агент в worktree

- `launch::new_command` (новая сессия, в том числе в новом worktree): если `<KEY>.md` существует, к запуску добавляется `--append-system-prompt` с короткой инструкцией: «Before starting, read the task analysis at `<path>`. It was made on the branches and commits listed in its header; treat `file:line` as approximate when your branch differs.» Если аналитика `outdated` — добавляется «The task changed after the analysis; it may be out of date.» Сам текст аналитики не вставляется.
- `resume_command` не меняется: контекст в сессии уже есть.

### UI

**Таб `Analysis`** в `TaskView` рядом с Description и Sessions (`TABS` в `TaskView.tsx`).

```
Analysis                                           [Re-run]
● Running · deep analysis · 23 turns · 6m 12s · 640k tokens
                                                   [Cancel]
───────────────────────────────────────────────────────────
⚠ Task changed since this analysis            (outdated)
⚠ analysed without code index: billing-storage-api
ⓘ billing-storage-api analysed on feature/PROJ-103, not master
<отрендеренный markdown>
```

- Состояния: нет аналитики (`Not analysed yet` + `Run`; для Done — `Not analysed: the task is done` + `Run`), в очереди (`Queued (2 ahead)`), идёт (этап `selecting repositories` / `deep analysis`, ходы, время, токены — из событий), готово, ошибка (текст + `Re-run`), отменено.
- Во время нового прогона показывается прошлый результат с полосой прогресса над ним.
- Пометки: `outdated`; «analysed without code index» (бинарника нет или хотя бы один выбранный репозиторий не проиндексирован — с перечислением); «index built on X, checkout on Y»; ветка не по умолчанию.
- Markdown рендерится на бэкенде (`pulldown-cmark` → очистка `ammonia`, как описание) и показывается в том же стиле, что описание (`.jira-content`). `file:line` — просто текст (код в моноширинном).
- **Карточка на доске:** маленький значок состояния (в очереди / идёт / готово / ошибка / outdated), без текста.
- Прогресс приходит событием `analysis-progress` (ключ, статус, этап, ходы, токены); состояние всех задач — командой `get_analysis_states()`, для одной — `get_analysis(key)` (метаданные + HTML).

### Конфиг

Таблица `[analysis]` в `config.toml`, с умолчаниями, в UI пока не выносится:

```toml
[analysis]
enabled = true
concurrency = 2
select_model = "sonnet"
select_max_turns = 20
select_timeout_min = 5
deep_max_turns = 200
deep_timeout_min = 45
debounce_min = 10
jira_mcp_server = "atlassian"
```

### AGENTS.md

Дописать:
- Устройство: модуль `analysis` (очередь, сбор контекста, запуск `claude -p`, хранение в `~/.jirmux/analysis`).
- Запреты: headless-аналитик запускается только с `--strict-mcp-config`, `--no-session-persistence`, `disableAllHooks`, `--permission-mode dontAsk`, `--setting-sources ""`, `--tools Read,Grep,Glob[,Bash]` и белым списком `--allowedTools` (git на чтение только как `git -C <выбранный репозиторий> <cmd> *` для `log`, `show`, `blame`, `diff`, `ls-files`, `rev-parse`, без широких шаблонов; codebase-memory-mcp и Jira-MCP только чтение) и с `--disallowedTools` для всех инструментов записи; агенту никогда не даются Write/Edit; файл результата пишет jirmux. `~/.claude.json` читается для сборки `--mcp-config`, временный файл с правами `0600` удаляется после прогона. Из git jirmux дополнительно ничего не вызывает (`symbolic-ref`, `rev-parse`, `show-ref` уже разрешены).

## Оставлено исполнителю

Точные тексты промптов и JSON Schema шага 1, разметка и стили таба и значка, формат события прогресса, структура модуля и разбиение на команды, способ отмены процессов (kill группы процессов), обработка пустого `repo_root` (аналитика не запускается, таб объясняет почему), полный список запрещённых инструментов записи.
