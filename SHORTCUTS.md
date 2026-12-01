# luckybird keyboard shortcuts

luckybird is a **modal** editor (vim-style). On startup you are in **NORMAL**
mode — keys are commands. Press `i` (or any other insert chord) to enter
**INSERT** mode where typing inserts text. `Escape` returns to NORMAL.

The current mode is shown on the left of the status line: `[NORMAL]` or
`[INSERT]`.

## Mode switching

| Key | From mode | Action |
|-----|-----------|--------|
| `i` | Normal | Enter Insert mode at cursor |
| `a` | Normal | Move right one char, then enter Insert mode |
| `o` | Normal | Open a new line **below**, enter Insert mode |
| `O` | Normal | Open a new line **above**, enter Insert mode |
| `Escape` | Insert | Return to Normal mode |

## Normal mode

| Key | Action |
|-----|--------|
| `h` / `j` / `k` / `l` | Move left / down / up / right |
| `w` | Move word forward |
| `b` | Move word backward |
| `e` | Move to the end of the word |

`w`, `b` and `e` stop at punctuation, which counts as a word of its own.

| `0` | Move to start of line |
| `$` | Move to end of line |
| `x` | Delete character under cursor |
| `u` | Undo |
| `p` | Paste from the system clipboard (whole lines go below) |
| `yy` / `dd` | Copy / cut the current line |
| `gg` / `G` | Start / end of file |
| `/`, `n`, `N` | Search, next, previous |
| `Ctrl-A` | Select all |
| `Ctrl-/` | Toggle line comment |
| Mouse | Click, drag to select, scroll |
| `v` / `V` | Visual / visual line selection |
| `y` (visual) | Copy selection |
| `d`, `x` (visual) | Cut selection |
| `Ctrl-C` / `Ctrl-X` | Copy / cut selection or current line |
| `Ctrl-r` | Redo |
| `q` | Quit (warns on unsaved changes) |

Visual modes: `v` selects characters, `V` whole lines; `y` copies, `d` / `x` cut, `p` replaces, `Escape` cancels.

## Insert mode

| Key | Action |
|-----|--------|
| Any printable character | Insert |
| `Enter` | Insert newline |
| `Tab` | Insert tab (expanded per `expand_tabs` config) |
| `Backspace` | Delete character before cursor |
| `Delete` | Delete character after cursor |
| `Escape` | Return to Normal mode |

## Always-on (works in any mode)

These chords use `Ctrl`/`Alt` modifiers, so they don't conflict with letter
commands and work the same in Normal and Insert.

| Key | Action |
|-----|--------|
| Arrow keys, Home, End, PageUp, PageDown | Movement (always available) |
| `Ctrl-N` | New file: asks for a path, creates it (and missing folders) and opens it. In Insert mode `Ctrl-N` asks for suggestions instead |
| `F5` | Reload the file from disk (if there are unsaved edits, only refreshes syntax highlighting) |
| `Ctrl-S` | Save (a file opened by name, even a new one like `luckybird hello.py`, is created on save) |
| `Ctrl-Z` | Undo |
| `Ctrl-Y` | Redo |
| `Ctrl-Q` | Quit (warns on unsaved changes; press again to discard) |
| `Ctrl-Shift-Q` | *Note: Windows reports this as Ctrl+Q — use `F10` instead* |
| `F10` | Force-quit (no confirmation) |
| `Ctrl-P` | File picker *(stub)* |
| `Ctrl-Shift-P` | Command palette *(stub)* |
| `Ctrl-D` | Select next match *(stub)* |
| `Ctrl-/` | Toggle comment *(stub)* |
| `Ctrl-A` / `Ctrl-X` / `Ctrl-C` / `Ctrl-V` | Select-all / cut / copy / paste *(stubs)* |
| `Ctrl-W` / `Ctrl-N` | Close / new buffer *(stubs)* |
| `Ctrl-Tab` / `Ctrl-Shift-Tab` | Next / previous buffer *(stubs)* |

Stubs match the chord and show `"<Cmd>: not yet implemented"` in the status
bar — the press is registered, the action is just not wired up yet.

## Quitting

- **Clean buffer:** `q` (in Normal), `Ctrl-Q`, or `F10` exits immediately.
- **Dirty buffer:** First `q` / `Ctrl-Q` warns; press again to discard and exit.
  Or save with `Ctrl-S` first. `F10` always force-quits regardless.

## Rebinding

All chords live in `~/.config/luckybird/config.toml` (Linux/macOS) or
`%APPDATA%\luckybird\config.toml` (Windows). User entries override the
built-in defaults entry-by-entry; you don't have to redeclare them all.

```toml
[keys]
# Mode-prefixed chords (`normal:` or `insert:`) only fire in that mode.
# Plain chords are global.
"normal:H"        = "move_line_start"
"normal:L"        = "move_line_end"
"normal:ctrl-c"   = "force_quit"
"insert:ctrl-j"   = "insert_newline"
"f12"             = "hover"
"ctrl-space"      = "trigger_completion"
```

### Chord syntax

- Modifiers (separated by `-`): `ctrl`, `alt`, `shift`, `super` (= `cmd` / `win`).
- Named keys: `enter`, `backspace`, `delete`, `tab`, `escape`, `space`,
  `up` / `down` / `left` / `right`, `home`, `end`, `pageup`, `pagedown`,
  `insert`, `f1`–`f24`, plus named symbols (`minus`, `slash`, `dot`, `comma`, …).
- Single character: just the character itself, e.g. `a`, `O`, `$`, `7`.

### Letter case and the `shift` modifier

- For **letter keys** the case is the chord. `i` and `I` are different chords;
  `shift-i` is **not** a valid form — write `I` directly.
- For **symbol keys** the shifted glyph is the chord: `$` (Shift+4), not `shift-4`.
- For **non-character keys** (Tab, F-keys, arrows) shift is a real modifier:
  `shift-tab`, `shift-f5`.
- For **Ctrl/Alt + letter** the chord is always lowercase: `ctrl-q` works
  whether or not the OS reports the spurious shift that Windows tags onto
  every Ctrl+letter event.

## Implemented vs stubbed

Implemented commands actually run; stubbed commands show
`"<Cmd>: not yet implemented"` in the status bar so you can verify the chord
matched.

**Implemented:** all movement, insert/delete, undo/redo, save, quit,
force_quit, hover, mode switching (normal/insert), `o`/`O` open-line.

**Stubbed:** `file_picker`, `command_palette`, `search`, `search_replace`,
`select_all`, `cut`, `copy`, `paste`, `close_buffer`, `new_buffer`,
`next_buffer`, `prev_buffer`, `toggle_comment`, `add_cursor_above`,
`add_cursor_below`, `select_next_match`, `goto_definition`,
`trigger_completion`.

## Actions menu (`Ctrl-Space` or `F1`, in any mode)

A searchable overlay with the actions that don't have their own key. Just start typing to filter the list (each word you type must appear in the entry). Move with the arrow keys, `Tab` / `Shift-Tab`, `Ctrl-N` / `Ctrl-P` or `Ctrl-J` / `Ctrl-K`; pick with `Enter`. `Esc` clears the search, and closes the menu when the search is empty. `Ctrl-Space` or `F1` closes it too. If your terminal does not send `Ctrl-Space`, use `F1`.

The language pickers work the same way.

| Action | What it does |
|--------|--------------|
| Save | Save the buffer |
| Save as... | Ask for a file name, write to it and use it as the buffer's name |
| Open... | Ask for a path and open it |
| Install syntax highlighting... | Pick a language; its tree-sitter grammar is built from source (needs `git` and a C compiler; no `tree-sitter` CLI) |
| Install language server... | Pick a language; its server is installed with `rustup`, `npm`, `go` or `cargo` |
| Quit / Quit without saving | Leave the editor |

Installs run in the background and report in the status line. Reopen a file afterwards to get highlighting.

## File explorer and buffers

Provided by the [explorer plugin](https://github.com/sahuishan01/luckybird-explorer). Install it from the actions menu: **Install plugin...** > `explorer` (needs `curl`). Its commands then appear under **Views**. `Alt-N`, `Alt-P` and `Ctrl-W` work without it.

| Key | Action |
|-----|--------|
| `Ctrl-E` | Open / focus the file explorer; press again to close it |
| `Ctrl-B` | Open / focus the buffer list; press again to close it |
| `Ctrl-T` | While a panel has focus: switch its style (explorer: sidebar / overlay; buffers: overlay / top bar / sidebar) |
| `Alt-N` / `Alt-P` | Next / previous buffer |
| `Ctrl-W` | Close the current buffer (press twice to discard unsaved changes) |
| `Esc` | Clear the search, then return to the editor |

**Sidebar tree:** `j` / `k` move, `Enter` opens a file or toggles a folder, `l` / `h` expand / collapse (`h` on a file jumps to its folder), `/` searches all files, `r` re-reads the disk, `q` returns to the editor. The sidebar stays visible after opening a file.

**Overlays** (explorer or buffers): type to filter, arrows or `Ctrl-J` / `Ctrl-K` move, `Enter` opens, `Ctrl-X` closes a buffer.

**Top bar and sidebar buffer list:** `h` / `l` or `j` / `k` move, `Enter` switches, `x` closes.

`.git`, `target` and `node_modules` folders are not listed. Chosen styles last until you quit.

## Changing shortcuts

Open the actions menu (`F1`) and choose **Keyboard shortcuts...**.

| Key in the panel | What it does |
|------------------|--------------|
| Type | Search by action, mode or key |
| Arrows, `Ctrl-J` / `Ctrl-K` | Move |
| `Enter` | Change: press the new key. If it is in use you are asked before it is taken |
| `Delete` | Remove the action's key |
| `Ctrl-R` | Restore the default key |
| `Esc` | Back / close |

- `F1` always opens the menu and cannot be reassigned.
- Single typing keys (letters, `Space`, `Enter`, `Tab`) can only be bound for Normal-mode actions.
- Keys your terminal or system intercepts never reach the editor, so they cannot be captured.
- Changes are saved to `keys.toml` next to `config.toml` (`%APPDATA%\luckybird\` on Windows). An empty command there means "unbound".
- Keys used *inside* a plugin panel (for example `Ctrl-T` in the explorer) are not configurable yet.

## Language servers

Open a saved source file and its server starts by itself, if installed (menu: **Install language server...**). Problems are underlined, their line numbers are coloured, and the message for the cursor line shows in the status bar.

| Key | Mode | Action |
|-----|------|--------|
| `K` | Normal | Show type and documentation (`j` / `k` scroll, `Esc` close) |
| `gd` or `F12` | Normal | Go to definition |
| `E` | Normal | List problems: this file, then errors in other files (such as a dependency that fails to build); `Enter` jumps |
| `Tab` | Insert | Accept the highlighted suggestion |
| `Ctrl-N` | Insert | Ask for suggestions now |

Suggestions pop up by the cursor as you type a word, after `.` and after `::`. Keep typing to narrow them. `Tab` accepts; `Up` / `Down` or `Ctrl-P` / `Ctrl-N` choose, and after choosing, `Enter` accepts too (otherwise `Enter` is a new line). `Esc` closes the popup.

Inferred types and parameter names appear in grey italics inside the line (they are not part of the file); turn them off with **Show / hide type hints**. rust-analyzer provides them; pyright does not.

All four are also in the actions menu under **Code** and can be rebound. `F5` restarts a server that stopped. The workspace is the outermost `Cargo.toml` for Rust, otherwise the nearest project file or `.git`. One server per language runs, rooted at the first file you opened for it.

## Indentation and formatting

| Key | Mode | Action |
|-----|------|--------|
| `>` / `<` | Normal | Indent / outdent the current line |
| `>` / `<` | Visual | Indent / outdent the selected lines (they stay selected) |
| `Shift-Tab` | Insert | Outdent the current line |
| `=` | Normal | Format the whole file |
| `Alt-F` | Any | Format the whole file |

New lines keep the current indentation, one step deeper after `{`, `(`, `[` (or `:` in Python).

Formatting uses the language's formatter, which must be on `PATH`: `rustfmt` (Rust), `ruff` or `black` (Python), `gofmt` (Go), `clang-format` (C, C++), `prettier` (JavaScript, TypeScript, JSON, HTML, CSS, YAML, Markdown), `taplo` (TOML). One `u` undoes it. To format when saving, use the menu (**Format when saving: on / off**, for this session) or set it in `config.toml`:

```toml
[editor]
format_on_save = true
```

## Editing commands (Normal mode)

Type a number first to repeat: `3j`, `5x`, `2dd`, `d3w`.

| Keys | Action |
|------|--------|
| `i` / `a` | Insert at / after the cursor |
| `I` / `A` | Insert at the start / end of the line |
| `o` / `O` | New line below / above |
| `d`, `c`, `y` + motion | Delete / change / copy that far, e.g. `dw`, `cw`, `y$`, `d}`, `dt)`, `ciw` |
| `dd` / `cc` / `yy` | Delete / change / copy whole lines |
| `D` / `C` / `Y` | Delete to line end / change to line end / copy line |
| `x` / `X` | Delete the character under / before the cursor |
| `s` / `S` | Change character / line |
| `r` + char | Replace the character |
| `~` | Switch upper / lower case |
| `J` | Join the next line to this one |
| `p` / `P` | Paste after / before |
| `u` / `Ctrl-r` | Undo / redo |
| `>` / `<` / `=` | Indent / outdent / format file |

Deleted and changed text goes to the clipboard.

| Motion | Moves to |
|--------|----------|
| `h` `j` `k` `l` | Left, down, up, right |
| `w` / `b` / `e` | Next word / previous word / end of word |
| `0` / `^` / `$` | Line start / first non-blank / line end |
| `gg` / `G` / `5G` | First line / last line / line 5 |
| `{` / `}` | Previous / next blank line |
| `%` | Matching bracket |
| `f` / `t` + char | Onto / just before the next such character on the line (`F` / `T` backwards) |
| `Ctrl-d` / `Ctrl-u` | Half a page down / up |
| `/`, `n`, `N`, `*` | Search, next, previous, search the word under the cursor |

## Using `jk` to leave Insert mode

Press `F1` > **Keyboard shortcuts...**, search `back to normal`, press `Enter`, then type `j` and `k`. This replaces the action's other keys. Typing `j` then `k` within a second returns to Normal mode.

## Cursor style

`F1` > **Cursor style...** sets the cursor for Normal, Insert and Visual mode separately: `j` / `k` choose the mode, `h` / `l` (or `Enter`) change the shape. Shapes: block, bar, underline, each steady or blinking. The change applies when the panel closes and is saved to `cursor.toml` next to `config.toml`.

You can also set it in `config.toml` (a choice made in the panel overrides this):

```toml
[cursor]
normal = "block"
insert = "blinking-bar"
visual = "underline"
```

Names: `block`, `blinking-block`, `bar`, `blinking-bar`, `underline`, `blinking-underline`. Your terminal draws the shape, and some older consoles ignore it.
