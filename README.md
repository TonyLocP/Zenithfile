# superfile-rs

A vim-flavoured TUI file manager for Linux, inspired by
[superfile](https://github.com/yorukot/superfile).

- Superfile-style layout: sidebar with the `superfile` title, bordered file panel with a path line and divider, preview, and the three bordered Processes/Metadata/Clipboard footer boxes (`F` toggles them)
- Reads existing `~/.config/superfile/config.toml` and themes
- Vim motions, counts, visual mode, operators, registers, marks, search and
  a `:` command line
- Background copy/move with a progress bar; `u` still undoes a finished paste
- `z` zoxide navigation, `s` fd file finder modal, and `Z` interactive fzf search fed by fd
- Image previews rendered with [chafa](https://hpjansson.org/chafa/) when it is
  installed (optional; text previews work without it)
- Syntax-highlighted previews: built-in lightweight highlighter by default, or
  `bat`/`batcat` when `code_previewer = "bat"`

## Build

```sh
cargo build --release
./target/release/spf-rs
```

Release builds are size-tuned (`opt-level = "z"`, fat LTO, `panic = "abort"`,
symbol stripping) and use `lld` with ICF; see `.cargo/config.toml`.

Optional helpers used when present: `fd` (`s` finder, `Z` fzf source), `fzf` (`Z`),
`zoxide` (`z`), `chafa` (image previews), `bat`/`batcat` (when
`code_previewer = "bat"`), `exiftool` (metadata),
`xdg-open` (Enter on a file). `e` and `E` use `editor` and `dir_editor` from
`config.toml`, then `$EDITOR`, then `nano`/`vi`; the terminal is suspended while
the editor runs. Invalid config values are rejected at startup, missing fields
are reported unless `ignore_missing_fields = true`, and missing startup paths
fall back through zoxide (when enabled) then the home directory. With
`auto_check_update = true`, newer Superfile releases are checked once a day
using a separate `spf-rs-lastCheckVersion` cache. With `debug = true`, keypresses
are appended to `data_dir/spf-rs.log` (separate from Superfile's own log).
Quitting with background jobs running asks for confirmation.

## Configuration

`spf-rs` reads the same `~/.config/superfile/config.toml` and theme files as
Superfile. On first run it creates the config, data, state and theme folders and
writes default `config.toml` and `hotkeys.toml` files when they are missing.
Supported keys:

- editor, dir_editor, `[open_with]`, `default_open_file_preview`,
  `show_image_preview`, `default_directory`
- `default_sort_type` (0 name, 1 size, 2 time, 3 type, 4 natural),
  `sort_order_reversed`, `case_sensitive_sort`, `file_size_use_si`
- `page_scroll_size`, `file_panel_extra_columns`, `file_panel_name_percent`
- `nerdfont`, `show_select_icons`, `transparent_background`
- `enable_file_preview_border`, `file_preview_width`, `code_previewer`
- `sidebar_width`, `sidebar_sections`, all `border_*` keys
- `metadata` (adds exiftool fields when installed), `enable_md5_checksum`, `zoxide_support`, `find_file_support`
- `cd_on_quit`, `show_panel_footer_info`

Theme files also support Superfile's modal/help keys: `help_menu_hotkey`,
`help_menu_title`, `modal_cancel_fg/bg`, and `modal_confirm_fg/bg`.

### Hotkeys

`hotkeys.toml` is read next to `config.toml`. Custom bindings are additive: a
key runs the matching Superfile action when it does not collide with a built-in
vim key, so motions and operators always keep priority. Supported actions
include `quit`, `cd_quit`, panel create/split/close/next/previous, list and page
movement, editor open, copy/cut/paste/delete, compress/extract, pin, sort,
hidden/footer toggles, help, zoxide, find, copy path/cwd, metadata, sidebar
focus, command line, SPF prompt and search. Use Superfile's key spelling
(`ctrl+x`, `shift+tab`, `pgup`, `enter`, `space`, single characters).

## Keys

| Key | Action |
| --- | --- |
| `h j k l` | parent / down / up / enter |
| counts, `gg`, `G` | jump around |
| `ctrl+d/u`, `ctrl+f/b` | half-page / full-page |
| `ctrl+o`, `ctrl+i` | jump back / forward through directory history |
| `H`, `L` | viewport top / bottom; if `hotkeys.toml` binds them to `history_back`/`history_forward`, those win |
| `J`, `K` | scroll the preview down / up |
| `f` | toggle the preview panel |
| `F` | toggle the panel footer |
| `v` | visual mode |
| `d` `y` `x` | operator-pending: `dd`, `yy`, `xx`, `d2j`, `dG`, `dgg`, … (`d` asks before moving to trash) |
| `p` | paste (copy or move); cut into the same directory or into a subtree is rejected |
| `.` | repeat the last trash, cut or paste |
| `u`, `ctrl+r` | undo, redo |
| `space`, `A`, `Esc` | toggle one, toggle all, clear selection |
| `a` | create a file, or a directory when the name ends with `/`; nested paths work, and a duplicate name picks the next `name(1).ext` |
| `r` | rename; if the target exists, asks before overwriting |
| `e`, `E` | open the file, or the current directory, in `editor` / `$EDITOR` |
| `D` | delete permanently after confirmation (no undo) |
| `P` | pin / unpin the current directory |
| `/`, `n`, `N` | search |
| `g/` | fuzzy-filter the panel (also `:filter <text>`); `Esc` clears it |
| `:` | command line: built-in commands (`:cd`, `:open`, `:split`, `:sort`, `:filter`, `:mkdir`, `:touch`, `:e`, `:hidden`, `:pwd`, `:help`, `:q`, `:!cmd`); any other input runs in the shell |
| `>` | SPF prompt: `open <path>`, `split`, or `cd <path>`; paths can be quoted or escaped, and `${VAR}` / `$(cmd)` substitutions work; other input shows an error; stays open after success unless `shell_close_on_success = true`. In an empty prompt, `:` and `>` switch between shell and SPF modes |
| `o`, `R` | sort menu, reverse sort |
| `I` | metadata for the hovered file |
| `ctrl+d` | focus the metadata footer (`j`/`k` scroll, `Esc` return); disabled when the footer is hidden |
| `m{a-z}`, `'{a-z}` | set / jump to mark |
| `"a`–`"z` | select register |
| `s`, `z`, `Z` | fd finder modal, zoxide modal, interactive fzf search fed by fd |
| `ctrl+a`, `ctrl+e` | zip the selection, extract the focused archive |
| `Tab` / `shift+Tab` | next / previous panel |
| `ctrl+n` / `ctrl+w` | new / close panel (up to 10 panels) |
| `ctrl+p` | focus the process footer (`j`/`k` browse, `Esc` return); disabled when the footer is hidden |
| `S` | focus the sidebar (`/` filters directories, `r` renames a pinned entry, `Enter` visits, `Esc` returns) |
| `ctrl+l` | refresh |
| mouse wheel | scroll the focused area (panels, sidebar, jobs, modals) |
| `Shift+↑/↓` | extend selection up/down |
| input editing | `←`/`→`, `Home`/`End`, `Delete`, `ctrl+a/e/u/k/w` |
| `q`, `Q` | quit; `Q` also writes `lastdir` for `cd`-on-quit shell integration (background jobs ask first) |
| `?` | help overlay (`/` fuzzy-search the entries, `q`/`Esc` close) |

### Yazi-style prefixes

| Prefix | Keys |
| --- | --- |
| `g` | `gg` top, `gh` home, `gc` `~/.config`, `gd` `~/Downloads`, `gp` `~/Projects` (falls back to `~/Pictures`, then home), `gt` Trash, `gT` `/tmp`, `gr` `/`, `gf` follow symlink, `go`/`g<space>` go-to prompt, `g/` fuzzy-filter the panel, `g.` hidden files |
| `c` | `cc` path, `cd` directory, `cf` filename, `cn` name without extension, `cw` cwd, `cC` file URL, `cD` directory URL |
| `t` | `tt`/`tn` new panel, `tw`/`tc` close, `t]`/`tl` next, `t[`/`th` previous |
| `,` | `,a` name, `,s` size, `,m` time, `,e` extension, `,n` natural, uppercase for reverse, `,r` reverse |

Copied text goes to `wl-copy`, `xclip` or `xsel` when available, and falls back
to OSC 52. The hidden-file and footer toggles persist in Superfile's own
`toggleDotFile` and `toggleFooter` files, so both programs share the setting.

## Command line

```sh
spf-rs [PATH]...                 # one panel per path; a file selects itself
spf-rs --chooser-file FILE       # e/E write the selection to FILE and quit
spf-rs --print-last-dir          # print the focused directory on exit
spf-rs path-list                 # config, data and state paths
spf-rs path-list --lastdir-file  # the lastdir file used by cd-on-quit
spf-rs --config-file FILE        # use another config.toml
spf-rs --hotkey-file FILE        # use another hotkeys.toml
spf-rs --with-config-override debug=true   # repeatable KEY=VALUE overrides
spf-rs --fix-hotkeys             # append missing Superfile hotkeys
spf-rs --fix-config-file         # append missing Superfile config fields
```

`Q` writes `cd '<directory>'` to the state file, matching Superfile's
`cd_on_quit.sh` shell function.

## License

MIT.
