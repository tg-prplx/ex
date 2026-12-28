<h1 align="center">ex</h1>
<p align="center">A terminal editor written in Rust, with VS Code-style shortcuts and no editing modes.</p>
<p align="center"><a href="#install">Install</a> · <a href="#shortcuts">Shortcuts</a> · <a href="#language-servers">Language servers</a> · <a href="#appearance">Appearance</a> · <a href="README.ru.md">По-русски</a></p>

![ex editing its own theme code in Tokyo Night, with the file explorer, tabs and minimap](.github/ex.png)

Open a project with `ex .`, press <kbd>Ctrl</kbd>+<kbd>P</kbd> to find a file, then start typing. Use <kbd>F1</kbd> to look up any command by name or shortcut.

## Install

Use a current [stable Rust toolchain](https://rustup.rs/) and a C compiler. On macOS, the Xcode Command Line Tools provide the compiler. On Windows, install the Visual Studio Build Tools with the C++ workload that rustup offers, and run ex in [Windows Terminal](https://aka.ms/terminal).

```sh
cargo install --locked --git https://github.com/tg-prplx/ex.git
```

Many systems already ship an `ex` command that starts a vi-style line editor. Check `command -v ex` before opening a file. To use this editor by default with a standard Cargo installation, put Cargo first in your shell's `PATH`:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
ex --version
```

On Windows there is usually no conflict: rustup adds Cargo's directory to `PATH`, so `ex` works in a new terminal.

To keep the system command as the default, run `~/.cargo/bin/ex` directly instead.

```sh
ex                          # Empty buffer
ex .                        # Current directory, focused on the explorer
ex src/main.rs Cargo.toml   # Two tabs
ex -- -notes.txt            # A filename starting with a dash
ex --no-session .           # Do not restore or save open tabs
```

From a local checkout, run `cargo run --release --locked -- .` without installing.

## Shortcuts

| Task | Keys |
| :--- | :--- |
| Command palette | `F1` or `Ctrl+K` |
| Find a file / search across files | `Ctrl+P` / `Ctrl+J` |
| Show or hide explorer / switch focus | `Ctrl+B` / `Ctrl+E` |
| New file / open a path | `Ctrl+N` / `Ctrl+O` |
| Save / save as / save all | `Ctrl+S` / `F2` / `Alt+S` |
| Previous / next tab | `Alt+←` / `Alt+→` |
| Find / next match / previous match | `Ctrl+F` / `F3` / `Shift+F3` |
| Replace all in this file / go to line | `Ctrl+R` / `Ctrl+G` |
| Select line / duplicate selection or line | `Ctrl+L` / `Ctrl+D` |
| Move lines / toggle line comment | `Alt+↑` or `Alt+↓` / `Ctrl+/` |
| Delete line / join lines / matching bracket | `Alt+K` / `Alt+J` / `Alt+M` |
| Undo / redo | `Ctrl+Z` / `Ctrl+Y` |
| Git changes / refresh explorer and Git | `F9` / `F5` |
| Next / previous Git change in this file | `Alt+N` / `Alt+P` |
| Close tab / quit | `Ctrl+W` / `Ctrl+Q` |
| Reopen closed tab / open recent file | `Ctrl+T` / `Alt+E` |

Project search matches literal text, ignores case and shows up to 250 results. Press `Enter` to open a match and `Alt+B` to jump back. You can also click tabs, drag to select text and scrub through a file on the minimap.

In the Find and Replace dialogs, `Alt+C` matches case, `Alt+W` matches whole words and `Alt+R` enables regular expressions. A regex replacement can use `$1`. `F1` also has commands to sort lines, trim trailing whitespace, change case and switch between LF and CRLF.

`Ctrl+C`, `Ctrl+X` and `Ctrl+V` use the system clipboard. Without a selection, copy and cut act on the current line. Terminal paste also works through bracketed paste.

Marks beside the line numbers show lines that differ from the Git index. `F1` → `Git: Revert Change at Cursor` restores one change.

Shortcuts with letters also work on a Russian keyboard layout.

## Files and sessions

With the explorer focused, `N` creates a file, `Shift+N` a folder, `R` renames and `Delete` moves the selected item to the system trash.

- Starting ex without file names restores the tabs you had open in that directory.
- If another program changes an open file, ex reloads it. Unsaved edits are never replaced; use `F1` → `Reload from Disk` to discard them.
- Unsaved text is backed up a couple of seconds after you stop typing and comes back after a crash. Your file changes only when you save.

Sessions, recent files and backups live in `$XDG_STATE_HOME/ex` or `~/.local/state/ex`, and in `%LOCALAPPDATA%\ex` on Windows.

## Language servers

Syntax highlighting works out of the box. For code navigation and diagnostics, install the server for your language and make sure its executable is on `PATH`. Open the project root with `ex .` so the server gets the right workspace.

| Language | Executable | Example install |
| :--- | :--- | :--- |
| Rust | `rust-analyzer` | `rustup component add rust-analyzer` |
| Python | `pyright-langserver` | `npm i -g pyright` |
| JavaScript, TypeScript, JSX, TSX | `typescript-language-server` | `npm i -g typescript typescript-language-server` |
| Go | `gopls` | `go install golang.org/x/tools/gopls@latest` |
| Shell | `bash-language-server` | `npm i -g bash-language-server` |
| HTML, CSS, JSON | `vscode-html-language-server`, `vscode-css-language-server`, `vscode-json-language-server` | `npm i -g vscode-langservers-extracted` |
| C, C++ | `clangd` | [LLVM](https://clangd.llvm.org/installation) |
| Swift | `sourcekit-lsp` | [Swift toolchain](https://www.swift.org/install/) |
| Lua | `lua-language-server` | [LuaLS](https://github.com/LuaLS/lua-language-server/releases) |

### Completion

After two letters, ex suggests nearby words even without a server. `Ctrl+Space` opens suggestions on demand. Server results take priority when available.

- Keep typing to filter. Use arrows, `PageUp` / `PageDown` or the mouse wheel to browse.
- Press `Tab` or click to accept. `Enter` inserts a newline unless you explicitly opened the list or navigated it. `Esc` dismisses it.
- In a snippet, type over the selected argument and press `Tab` to move to the next numbered placeholder.

### Optional inline AI (Apple Silicon)

Run `sh scripts/install-wisp.sh` with [uv](https://docs.astral.sh/uv/) installed, then restart ex. The installer downloads [Wisp Coder 110M](https://huggingface.co/philipjohnbasile/wisp-coder-110m) (201 MB of weights) and an isolated MLX environment under `~/.local/share/ex/wisp`. No LM Studio, API key or listening server. The editor runs inference offline in a child process.

After a pause, suggestions appear in gray. `Tab` accepts the suggestion, `Esc` cancels it, and `Alt+\` requests one explicitly. The regular completion menu takes priority. Use `F1` → `Toggle AI Completion` to unload or re-enable Wisp. The first suggestion takes longer while the model loads.

### Navigation

Try `F12` on a function call to open its definition, `Shift+F12` to find references and `Alt+B` to return. Available actions depend on the server.

| Task | Keys |
| :--- | :--- |
| Suggestions / hover information | `Ctrl+Space` / `F4` |
| File symbols / problems | `F6` / `F8` |
| Format document / rename symbol | `Alt+F` / `Shift+F2` |

Renaming a symbol opens every affected file as an unsaved tab. Check the result, then press `Alt+S`.

If a server was installed while ex was open, run `Restart Language Servers` from `F1`. If you changed `PATH`, restart ex from the updated shell.

## Appearance

Press `F10` to cycle through **Dark+**, **Tokyo Night** (pictured) and **Catppuccin Mocha**. `F7` toggles the minimap and `F11` switches to Zen mode.

Use a true-color terminal and select a [Nerd Font](https://www.nerdfonts.com/) in its settings. If icons appear as squares, run `Toggle Nerd Font Icons` from `F1`. The same menu has `Toggle Render Whitespace`.

Changes persist in `$XDG_CONFIG_HOME/ex/appearance.json`, or `~/.config/ex/appearance.json` by default (`%APPDATA%\ex\appearance.json` on Windows). To reproduce the screenshot's settings:

```json
{
  "theme": "TokyoNight",
  "icons": true,
  "minimap": true,
  "whitespace": false
}
```
