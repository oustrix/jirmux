# jirmux — автообновление из GitHub-релизов

## Зачем
Видеть версию приложения и обновляться одной кнопкой из релизов публичного репозитория `github.com/oustrix/jirmux`, без ручной пересборки.

## Цели
- Версия видна в шапке доски (`v0.1.0`) и в настройках (блок «О приложении»).
- Тихая проверка последнего релиза при запуске и раз в 6 часов; при наличии новой версии в шапке кнопка «Обновить до vX.Y.Z».
- Кнопка «Проверить обновления» в «О приложении».
- Обновление только по клику: прогресс скачивания → «Перезапустить».
- Выпуск релиза: тег `vX.Y.Z` → GitHub Actions собирает и публикует подписанный релиз с `latest.json`.

## Не цели
- Тихая установка без клика; каналы beta/stable; откат версии; Apple-подпись и нотаризация.

## Анти-цели
- Установка неподписанного или чужого архива (подпись updater обязательна).
- Приватный ключ подписи в репозитории или у агента.
- Ошибка проверки обновлений ломает доску.

## Ограничения
- Репозиторий публичный: endpoint `https://github.com/oustrix/jirmux/releases/latest/download/latest.json`, без авторизации.
- Пара ключей updater генерируется пользователем (`npm run tauri signer generate`); публичный ключ — в `tauri.conf.json`, приватный и пароль — в секретах GitHub (`TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`).
- Сборка в CI на `macos-latest` (Apple Silicon), бандл `app` + updater-артефакты (`createUpdaterArtifacts: true`).

## Подходы
| Подход | Плюсы | Минусы |
|---|---|---|
| **tauri-plugin-updater + tauri-action** — выбран | Официальный путь: проверка подписи, загрузка, установка, `latest.json` генерирует CI | Нужна пара ключей и секреты в GitHub |
| Свой код: GitHub API + скачивание + замена бандла | Без ключей | Нет проверки подлинности, замена работающего `.app` вручную — хрупко |
| Только уведомление со ссылкой на релиз | Проще всего | Не «нажать и обновиться» — не то, что просили |

## Как устроено
- Rust: плагины `tauri-plugin-updater` и `tauri-plugin-process` (relaunch); capability-разрешения `updater:default`, `process:allow-restart`.
- Фронтенд: `src/updater.ts` — `checkForUpdate()`, `downloadAndInstall(onProgress)`, `relaunch()`; хук `useUpdater()` (проверка при старте и каждые 6 ч, состояние `idle | checking | available(version) | downloading(pct) | ready | error(msg) | upToDate`); версия через `@tauri-apps/api/app` `getVersion()`.
- UI: в шапке Board — `vX.Y.Z` и, при `available`, кнопка «Обновить до vX.Y.Z»; в Settings — блок «О приложении» с версией, «Проверить обновления», прогрессом и «Перезапустить».
- CI: `.github/workflows/release.yml` по push тега `v*`: checkout, Node, Rust, `npm ci`, `tauri-apps/tauri-action` с `releaseDraft: false`, ключи из секретов.
- README: раздел «Релизы» — генерация ключей, секреты, как выпустить версию (поднять `version` в `tauri.conf.json`/`package.json`/`Cargo.toml`, тег, push).

## Решено пользователем
- Публичный репозиторий `oustrix/jirmux`; обновление по кнопке; версия видна в приложении.

## На усмотрение строителя
- Точная вёрстка, тексты ошибок, как выглядит прогресс.
