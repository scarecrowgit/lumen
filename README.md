# Lumen

Личный харнесс для ИИ-агента: окно на [GPUI](https://github.com/zed-industries/zed), фоновый процесс `lumend`, движок [jcode](https://github.com/1jehuang/jcode) и песочница на bubblewrap. Ранняя версия.

## Что нужно

- Linux x86_64 с Wayland и [Nix](https://nixos.org/download/).
- jcode ровно версии 1.2.4 в `PATH`: с другой `lumend` не запустится.
- Ключ Anthropic или любой адрес, совместимый с OpenAI. Для демо ключ не нужен.

```
git clone https://github.com/scarecrowgit/lumen && cd lumen
nix-build
./result/bin/lumen --demo
```

## Запуск

```
lumen --demo      # учебный проект и сценарная модель, ключ не нужен
lumen             # по-настоящему: спросит адрес, ключ и папку
lumen run "…"     # один запрос из терминала (--continue, --resume, --model, --effort, --mode, --output-format, --json); читает и stdin
lumen chats       # список чатов этой папки (--all — всех)
lumen doctor      # проверит jcode, песочницу и модель
lumen stop        # остановит фоновый процесс
```

Демо живёт отдельно, в `~/.local/share/lumen-demo`, и не трогает `~/.config/lumen` и `~/.claude`. Код учебного проекта возвращается к исходному при каждом запуске `lumend --demo`.

**Модель в демо — сценарий** (`crates/lumend/src/demo.rs`), она знает несколько сцен. Остальное настоящее: ход ведёт jcode, команды идут через bubblewrap, файлы меняются.

## Как устроено

```
lumen (окно) ─┐
              ├─ сокет ─ lumend ─ сокет ─ jcode (свой экземпляр)
lumen run ────┘            ├─ tools.rs        инструменты и путь каждого вызова
                           ├─ policy.rs       правила и режимы, чистые функции
                           ├─ sandbox.rs      bubblewrap
                           ├─ automations.rs  проверки gate, события, расписание
                           ├─ library.rs      инструкции, скиллы, расширения
                           ├─ trust.rs        доверие к содержимому файлов
                           ├─ context.rs      что видит модель и отчёт об этом
                           ├─ mcp.rs          клиент MCP
                           └─ engine.rs       единственное место, которое знает про jcode
```

- `lumen-proto`: типы, формат автоматизаций, клиент сокета.
- `lumen-ui`: токены Lumen, кнопки, поле ввода, лучи, Markdown.
- `lumen-app`: экраны.

Окно ничего не решает: отправляет запрос и рисует следующий снимок состояния.

## Сборка и проверка

nixpkgs и ревизия GPUI закреплены, те же, что у [ashd](https://github.com/scarecrowgit/ashd). Модульные тесты идут через [Relax](https://github.com/makepad/relax), без полной сборки.

```
nix-build                                    # пакет: lumen, lumend, шрифты, bubblewrap
nix-shell --run 'relax test lumen-proto && relax test lumen-ui && relax test --allow-c lumend --lib'     # модульные тесты через Relax
nix-shell --run 'relax check --allow-c lumen-app'     # проверка окна без сборки
nix-shell --run 'cargo build && python3 tests/e2e.py target/debug/lumend'
cd tests && nix-shell ../shell.nix --run 'python3 tour.py ../target/debug /tmp/shots'
```

Окно под Relax пока не запускается: он не компилирует `BackendOptions::default` из wgpu. Поэтому `tour.py` нужна обычная сборка (`target/debug` или `result/bin`). `tests/relax/` готова к тому времени, когда Relax это научится. `cpufeatures` закреплён на 0.3.1: сборочный скрипт 0.3.2 Relax не выполняет.

`live.py` проверяет то же на живой модели (`LIVE_ENDPOINT=… LIVE_KEY=… python3 tests/live.py result/bin/lumend`), тратит немного токенов. `e2e.py` гоняет настоящий jcode без окна. `tour.py` снимает все экраны во вложенной безэкранной сессии. Живой рабочий стол не затрагивается.

`LUMEN_TRACE=1` пишет в журнал обмен с jcode, `LUMEN_PATIENCE_MS` меняет 95 секунд ожидания, `LUMEN_REDUCED_MOTION=1` убирает движение.

## Что устроено не так, как можно ожидать

- История и запуски лежат в JSON-файлах, без базы.
- Ключ модели хранит Lumen (`~/.local/share/lumen/key`, права 0600) и передаёт jcode через окружение.
- Модели: копии с effort в имени (`…-high`) свёрнуты в основную, если она сама принимает этот уровень; effort уходит полем `reasoning_effort`. Модели без инструментов в список не попадают. Избранное и скрытые лежат в `settings.toml` (`starred_models`, `hidden_models`).
- Адрес описан в личном конфиге jcode как провайдер `lumen`: только так jcode передаёт effort моделям, которых не знает по имени.
- После обновления окно само заменяет старый `lumend`, если ни один чат не занят.
- Текст в GPUI не выделяется, поэтому у Lumen свой: `lumen_ui::select::text`. Новый текст, который стоит копировать, создавай им, а не строкой. Анимации собраны в `lumen_ui::motion`, меню открываются через `Shell::as_menu` (появление, исчезание, закрытие по клику мимо). `LUMEN_REDUCED_MOTION=1` убирает движение.
- Входы jcode (`Use my jcode logins`) не подключаются. Работают Anthropic API и адреса, совместимые с OpenAI.
- `Branch` копирует чат целиком, а не до выбранного сообщения.
- `session.end` приходит, когда `lumend` останавливается, для чатов, где с его запуска было сообщение; после `SIGKILL` не приходит.
- Дешёвой модели для заголовков нет: заголовок берётся из первого сообщения.
- MCP — stdio и HTTP (`"type": "http"`), без OAuth: токен задаётся в `headers`. Сеть серверу по stdio включается полем `"network": true` в `mcp.json`, списка папок нет.
- Нет `Allow Nix builds`, дополнительных путей песочницы и модуля home-manager.

## Границы защиты

- Песочница не виртуальная машина. Команда с сетью может отправить содержимое папки наружу.
- Код, который агент написал в проекте, опасен ровно настолько, насколько вы его запускаете сами: `make`, тесты, вложенный репозиторий со своим `.git/config`. Песочница бережёт `.git/config`, `.git/hooks` и подмодули этого репозитория, а `.git/commondir` убирает сразу после появления.
- Доверие к папке охватывает файлы, которые названы в командах автоматизаций и серверов. Что запустит `make check`, оно не знает.

GPL-3.0-or-later.
