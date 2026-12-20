<h1 align="center">ex</h1>
<p align="center">Терминальный редактор на Rust с привычными сочетаниями клавиш из VS Code. Сразу открываешь файл и печатаешь.</p>
<p align="center"><a href="#установка">Установка</a> · <a href="#клавиши">Клавиши</a> · <a href="#языковые-серверы">Языковые серверы</a> · <a href="#оформление">Оформление</a> · <a href="README.md">English</a></p>

![ex с открытым кодом собственной темы Tokyo Night, деревом файлов, вкладками и мини-картой](.github/ex.png)

Открой проект командой `ex .` и нажми <kbd>Ctrl</kbd>+<kbd>P</kbd>, чтобы найти файл. Если забыл сочетание клавиш, нажми <kbd>F1</kbd>. В палитре можно искать и по названию команды, и по клавишам.

## Установка

Понадобятся [актуальная стабильная версия Rust](https://rustup.rs/) и компилятор C. На macOS он входит в Xcode Command Line Tools.

```sh
cargo install --locked --git https://github.com/tg-prplx/ex.git
```

Во многих системах команда `ex` уже запускает строчный редактор из семейства vi. Проверь путь через `command -v ex`. Если Cargo установлен в стандартный каталог, поставь его в начало `PATH` в настройках своей оболочки:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
ex --version
```

Если хочешь оставить системный `ex` по умолчанию, запускай редактор напрямую через `~/.cargo/bin/ex`.

```sh
ex                          # Пустой буфер
ex .                        # Текущий каталог, фокус на дереве файлов
ex src/main.rs Cargo.toml   # Две вкладки
ex -- -notes.txt            # Имя файла начинается с дефиса
```

Из клонированного репозитория можно запустить без установки: `cargo run --release --locked -- .`.

## Клавиши

| Действие | Клавиши |
| :--- | :--- |
| Палитра команд | `F1` или `Ctrl+K` |
| Найти файл / найти текст в проекте | `Ctrl+P` / `Ctrl+J` |
| Показать или скрыть дерево / переключить фокус | `Ctrl+B` / `Ctrl+E` |
| Создать файл / открыть по пути | `Ctrl+N` / `Ctrl+O` |
| Сохранить / сохранить как | `Ctrl+S` / `F2` |
| Предыдущая / следующая вкладка | `Alt+←` / `Alt+→` |
| Найти / следующее совпадение / предыдущее | `Ctrl+F` / `F3` / `Shift+F3` |
| Заменить всё в файле / перейти к строке | `Ctrl+R` / `Ctrl+G` |
| Выделить строку / дублировать выделение или строку | `Ctrl+L` / `Ctrl+D` |
| Переместить строки / переключить комментарий | `Alt+↑` или `Alt+↓` / `Ctrl+/` |
| Отменить / повторить | `Ctrl+Z` / `Ctrl+Y` |
| Изменённые файлы Git / обновить дерево и статус Git | `F9` / `F5` |
| Закрыть вкладку / выйти | `Ctrl+W` / `Ctrl+Q` |

Поиск по проекту ищет обычный текст без учёта регистра и показывает до 250 результатов. `Enter` открывает совпадение, `Alt+B` возвращает назад. Мышью можно переключать вкладки, выделять текст и перемещаться по мини-карте.

`Ctrl+C`, `Ctrl+X` и `Ctrl+V` используют утилиты macOS `pbcopy` и `pbpaste`. Без выделения копируется или вырезается вся строка. Также можно вставлять текст средствами терминала через bracketed paste.

## Языковые серверы

Подсветка синтаксиса работает без дополнительных пакетов. Для навигации по коду и диагностики установи нужный сервер и убедись, что его исполняемый файл доступен в `PATH`. Запускай `ex .` из корня проекта, чтобы сервер получил правильный рабочий каталог.

| Язык | Исполняемый файл | Пример установки |
| :--- | :--- | :--- |
| Rust | `rust-analyzer` | `rustup component add rust-analyzer` |
| Python | `pyright-langserver` | `npm i -g pyright` |
| JavaScript, TypeScript, JSX, TSX | `typescript-language-server` | `npm i -g typescript typescript-language-server` |
| Go | `gopls` | `go install golang.org/x/tools/gopls@latest` |
| Shell | `bash-language-server` | `npm i -g bash-language-server` |
| HTML, CSS, JSON | `vscode-html-language-server`, `vscode-css-language-server`, `vscode-json-language-server` | `npm i -g vscode-langservers-extracted` |
| C, C++ | `clangd` | [LLVM](https://clangd.llvm.org/installation) |
| Swift | `sourcekit-lsp` | [Swift](https://www.swift.org/install/) |
| Lua | `lua-language-server` | [LuaLS](https://github.com/LuaLS/lua-language-server/releases) |

Поставь курсор на вызов функции. `F12` откроет определение, `Shift+F12` покажет места использования, `Alt+B` вернёт назад. Набор доступных действий зависит от сервера.

| Действие | Клавиши |
| :--- | :--- |
| Автодополнение / информация под курсором | `Ctrl+Space` / `F4` |
| Символы файла / ошибки и предупреждения | `F6` / `F8` |
| Форматировать документ | `Alt+F` |

Если установил сервер при открытом редакторе, вызови `Restart Language Servers` через `F1`. Если менял `PATH`, перезапусти ex из оболочки с новым окружением.

## Оформление

`F10` переключает темы **Dark+**, **Tokyo Night** (на снимке) и **Catppuccin Mocha**. `F7` показывает и скрывает мини-карту, `F11` включает режим Zen.

Выбери [Nerd Font](https://www.nerdfonts.com/) в настройках терминала с поддержкой True Color. Если вместо иконок видны квадраты, нажми `F1` и выбери `Toggle Nerd Font Icons`. Там же можно включить отображение пробелов через `Toggle Render Whitespace`.

Редактор сохраняет настройки в `$XDG_CONFIG_HOME/ex/appearance.json`, по умолчанию в `~/.config/ex/appearance.json`. Для вида как на снимке:

```json
{
  "theme": "TokyoNight",
  "icons": true,
  "minimap": true,
  "whitespace": false
}
```
