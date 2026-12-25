# Сборка и устройство VKA

## Требования

- Windows 10/11 x64
- Rust (stable, target `x86_64-pc-windows-msvc`) с компонентами `rustfmt` и `clippy`
- Visual Studio Build Tools (компоненты C++ x64) и Windows SDK

## Сборка

Из корня проекта выполните:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\build.ps1
```

Скрипт сам находит компилятор MSVC и Windows SDK, проверяет форматирование (`cargo fmt --check`), собирает `vka.exe`, прогоняет Clippy с `-D warnings`, запускает тесты и упаковывает однофайловый установщик `dist\VKA-0.2.1-Setup.exe`.

Если все зависимости уже в кэше Cargo, можно добавить флаг `-Offline`.

## Структура проекта

| Файл | Назначение |
|---|---|
| `src/main.rs` | Точка входа, цикл сообщений Win32, DPI, медиа-клавиши, трей и перетаскивание файлов |
| `src/ui.rs` | Отрисовка интерфейса в 32-битном `DIBSection` с SDF-антиалиасингом, сайдбар, экраны входа, списки и плеер |
| `src/app.rs` | Состояние приложения, навигация, кэш разделов, очереди событий и фоновые задачи |
| `src/vk.rs` | Работа с API VK, загрузка аудио/плейлистов/друзей, пошаговый вход по номеру и проверка профилей |
| `src/qr.rs` | Авторизация по QR-коду (создание, опрос статуса, ввод кода подтверждения) |
| `src/auth.rs` | Поля ввода Win32 `EDIT` и хранение токена в Windows Credential Manager |
| `src/player.rs` | Выделенный поток WinRT `MediaPlayer` и `AdaptiveMediaSource` для HLS/DASH |
| `src/queue.rs` | Очередь воспроизведения, перемешивание и режимы повтора |
| `src/library.rs` | Чтение тегов (`lofty`), декодирование обложек, импорт/экспорт M3U и сохранение `library.json` |
| `src/settings.rs` | Greyscale-палитры, сохранение `settings.json`, автозапуск и открытие папки данных |
| `src/updater.rs` | Проверка обновлений на GitHub Releases, скачивание и автоматическая установка |
| `src/setup.rs` | Однофайловый установщик и деинсталлятор (`VKA-0.2.1-Setup.exe`, поддержка `--silent`) |
| `build.rs` | Вшивание иконки `assets/vka.ico` и метаданных исполняемого файла |

## Как устроен установщик

`vka-setup` вшивает готовый `dist\VKA.exe` через `include_bytes!`. При запуске он:

1. Копирует `VKA.exe` и себя (`uninstall.exe`) в `%LOCALAPPDATA%\Programs\VKA`.
2. Создаёт ярлыки `VKA.lnk` на рабочем столе и в меню «Пуск».
3. Регистрирует запись в `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\VKA`.

Запуск с флагом `--uninstall` удаляет ярлыки, запись из реестра и `VKA.exe`, не трогая пользовательскую медиатеку в `%LOCALAPPDATA%\VKA`.

## Тесты

Обычный прогон выполняется в `build.ps1` и включает 19 модульных и интеграционных тестов (очередь, поиск, фильтры, разбор ответов VK, выбор потоков, настройки, M3U и проигрывание WAV-файла).

Отдельно есть ручной тест проверки живого QR-ответа от серверов VK:

```powershell
cargo test --bin vka --locked --release qr::tests::live_waiting -- --ignored
```
