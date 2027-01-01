# Zenithfile

A fast, vim-flavoured terminal file manager for Linux, written in Rust and
inspired by [Superfile](https://github.com/yorukot/superfile) and
[Yazi](https://github.com/sxyazi/yazi).

It keeps Superfile's layout and config format, and adds Yazi-style tabs,
cross-directory selection, rich previews, and Lua plugins. Text files open in
your editor on top of the file manager in the same terminal.

- Superfile-style layout: sidebar with the `zenithfile` title, bordered file panel with a path line and divider, preview, and the three bordered Processes/Metadata/Clipboard footer boxes (`F` toggles them)
- Reads `~/.config/zenithfile/config.toml` and themes; open panels refresh automatically when their directory changes on disk
- Vim motions, counts, visual mode, operators, search and a `:` command line
- Background copy/move with a gradient progress bar from the theme's `gradient_color`; `u` still undoes a finished paste
- `z` zoxide navigation, `s` fd file finder modal (Ctrl+J/K or Ctrl+N/P move the selection), and `Z` interactive fzf search fed by fd
- Image previews use the Kitty graphics protocol in Ghostty/Kitty/WezTerm,
  and Sixel in foot and other sixel terminals (inside tmux, set
  `allow-passthrough on`), with full-resolution images,
  video thumbnails via `ffmpeg`, and first-page PDF previews via `pdftoppm`;
  previews share Yazi's cache (`$TMPDIR/yazi-$UID`), and chafa or
  `pdftotext` is the fallback
- Archive previews list the contents of zip, tar, 7z, rar and related files
- Tabs (workspaces) like Yazi: `tt` opens a new tab and numbers switch tabs
- Selection is shared across directories inside a tab, like Yazi
- Lua plugins from Zenithfile's plugin folder or Yazi's plugin folder (`:plugin`)
- `Q` quits and lets a small shell function `cd` into the current directory
- Syntax-highlighted previews: built-in lightweight highlighter by default, or
  `bat`/`batcat` when `code_previewer = "bat"`

## Build

```sh
cargo build --release
./target/release/zenithfile
```

Release builds are size-tuned (`opt-level = "z"`, fat LTO, `panic = "abort"`,
symbol stripping) and use `lld` with ICF; see `.cargo/config.toml`.

Optional helpers used when present: `fd` (`s` finder, `Z` fzf source), `fzf` (`Z`),
`zoxide` (`z`), `chafa` (fallback image previews), `ffmpeg` (video
thumbnails), `bat`/`batcat` (when
`code_previewer = "bat"`), `exiftool` (metadata),
`xdg-open` (Enter on a file), `pdftoppm` and `pdftotext` (PDF previews),
`unzip`, `tar`, `7z`, `unrar` (archive listings), `mpv` (`!` plays a video).
`e` and `E` use `editor` and `dir_editor` from
`config.toml`, then `$EDITOR`, then `nano`/`vi`; the terminal is suspended while
the editor runs. Invalid config values are rejected at startup, missing fields
are reported unless `ignore_missing_fields = true`, and missing startup paths
fall back through zoxide (when enabled) then the home directory. With
`auto_check_update = true`, newer Superfile releases are checked once a day
using a separate `zenithfile-lastCheckVersion` cache. With `debug = true`, keypresses
are appended to `data_dir/zenithfile.log` (separate from Superfile's own log).
Quitting with background jobs running asks for confirmation.

## Configuration

`zenithfile` uses its own folders: `~/.config/zenithfile` for `config.toml`,
`hotkeys.toml`, `theme/` and `plugins/`, `~/.local/share/zenithfile` for data,
and `~/.local/state/zenithfile` for state. It does not read or write Superfile's
folders. On first run it creates these folders and writes default `config.toml`
and `hotkeys.toml` files when they are missing. The file format stays compatible
with Superfile, so you can copy your settings there.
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

## Image previews

Images and video thumbnails are decoded in a background worker and shown with
the Kitty graphics protocol when the terminal supports it (Ghostty, Kitty,
WezTerm), or with Sixel in foot and other sixel terminals (detected from
`TERM` or the terminal's DA1 reply). Previews are capped to Yazi's `[preview]` limits and stored in
Yazi's shared cache (`$TMPDIR/yazi-$UID`, or Yazi's configured
`preview.cache_dir`) using Yazi's cache key, so both programs reuse the same
entries. Video frames are extracted with `ffmpeg` at up to 1920x1080 and cached
the same way. PDFs show their first page as an image (via `pdftoppm`), or their
text via `pdftotext` when images are off or the terminal has no Kitty support.
Archive files show a listing from `unzip -l`, `tar -tf`, `7z l` or `unrar lb`.
Inside tmux the protocol needs tmux passthrough; add this to `~/.tmux.conf` and
restart tmux:

```tmux
set -g allow-passthrough on
```

Without Kitty or Sixel support, or inside tmux with passthrough off, previews
fall back to coloured chafa block art.

### Video seeking and playback

While a video is previewed, `Shift+Left` and `Shift+Right` seek the thumbnail
back or forward 5 seconds. `!` plays the hovered video with `mpv` when `mpv` is
installed (else it opens the file normally). `Enter`/`o` still use the default
program or `[open_with]`.

### Tabs (workspaces)

`tt` (also `Ctrl+t`) opens a new tab in the current directory. Up to 9 tabs can
be open. Each tab keeps its own panels, directory, and selection.

| Key | Action |
| --- | --- |
| `t t`, `ctrl+t` | new tab in the current directory |
| `1` … `9` | switch to tab 1 … 9 (when more than one tab is open) |
| `[`, `]` | previous / next tab |
| `{`, `}` | swap the current tab with the previous / next tab |
| `t c` | close the current tab (quits when it is the last tab) |
| `ctrl+c` | close the current panel if there are extra panels, otherwise close the current tab; quits after the last tab |
| `t r` | rename the tab: opens `:tabrename ` on the command line |

Commands: `:tabnew`, `:tabclose`, `:tabnext`, `:tabprev`, `:tabrename <name>`.
The tab bar appears at the top of the file panel area when more than one tab is
open. Numbers still work as counts (for example `5j`) while only one tab is
open; with two or more tabs they switch tabs, matching Yazi.

### Cross-directory selection

Selected items stay selected when you change directory, just like Yazi. `Space`
toggles the hovered item, `A` selects everything in the current directory,
`Esc` clears the whole selection, and `yy`/`xx`/`dd`/`dd`/`D`/`p` act on all
selected paths, even when they come from different directories. The footer
shows the total selected count. Each tab has its own selection.

## Lua plugins

Plugins are loaded from `~/.config/zenithfile/plugins` (or the config folder
selected by XDG) and from Yazi's `~/.config/yazi/plugins`. A plugin is
`<name>.yazi/main.lua`, `<name>.yazi/init.lua`, `<name>/init.lua`,
`<name>/main.lua`, or `<name>.lua`. List them with `:plugin` or `:plugins` and
run one with `:plugin <name> [args]`. You can also bind a plugin in
`hotkeys.toml` with the action name `plugin:<name> [args]`.

A plugin returns a table with an `entry` (Yazi style: `function(_, job)`) or
`main` function. `job.args` holds positional arguments (`job.args[1]`, …) and
`--key=value` flags. The runtime provides:

- `ya.emit(command, args)` / `ya.manager_emit`: `cd`, `open`, `enter`, `reveal`,
  `quit`, `refresh`, `tab_create`, `tab_switch`, `shell`, `select`, `escape`
- `ya.notify{ title = ..., content = ..., level = ... }`, `ya.dbg(...)`
- `ya.sync(fn)` (returns the function; call it directly)
- `spf.notify(text)`, `spf.cd(path)`, `spf.open(path)`, `spf.exec(cmd)`
- `cx.active.current.cwd`, `cx.active.current.hovered` (`name`, `url`,
  `cha.is_dir`, `cha.is_regular`), `cx.active.selected`, `cx.active.yanked`
- minimal `fs.cha(url)` and `fs.file(url)` helpers

This covers simple Yazi plugins such as `smart-enter`; full Yazi plugins that
need the complete `ya` / `Command` / async API are not supported yet.

Example `~/.config/zenithfile/plugins/hello.yazi/main.lua`:

```lua
local function entry(_, job)
  spf.notify("hello " .. tostring(job.args[1] or "world"))
  ya.emit("cd", { job.args[1] })
end
return { entry = entry }
```

Run it with `:plugin hello /tmp`.

## cd on quit (Shift+Q)

`Q` quits and records the focused directory so the shell can `cd` into it;
`q` quits without changing the shell directory. A program cannot change its
parent shell's directory directly, so each shell needs a small wrapper (Yazi
works the same way). Put the binary on `PATH` first:

```sh
cargo build --release
cp target/release/zenithfile ~/.local/bin/zenithfile
```

Install the wrapper for your shell:

- fish: `cp contrib/zenithfile.fish ~/.config/fish/functions/zenithfile.fish`
- zsh: copy `contrib/zenithfile.zsh` to `~/.config/zsh/zenithfile.zsh` and add
  `source ~/.config/zsh/zenithfile.zsh` to `~/.config/zsh/.zshrc`
- nushell: copy `contrib/zenithfile.nu` to `~/.config/nushell/zenithfile.nu`
  and add `source ~/.config/nushell/zenithfile.nu` to
  `~/.config/nushell/config.nu`

The wrapper passes `--cwd-file` (a temporary file) to the binary, enables tmux
pane passthrough while it runs, and `cd`s to the recorded directory after a
Shift+Q quit. With `cd_on_quit = true` in `config.toml`, every quit changes the
directory. `Q` also writes Superfile-compatible `cd '<directory>'` to the
lastdir state file.

## Keys

| Key | Action |
| --- | --- |
| `h j k l` | parent / down / up / enter |
| counts, `gg`, `G` | jump around |
| `ctrl+d/u`, `ctrl+f/b` | page down / page up |
| `ctrl+o`, `ctrl+i` | jump back / forward through directory history |
| `g<space>` | jump to a subdirectory of the current directory (fuzzy picker) |
| `H`, `L` | viewport top / bottom; if `hotkeys.toml` binds them to `history_back`/`history_forward`, those win |
| `J`, `K` | scroll the preview down / up |
| `f` | toggle the preview panel |
| `F` | toggle the panel footer |
| `v` | visual mode |
| `d` `y` `x` | operator-pending: `dd`, `yy`, `xx`, `d2j`, `dG`, `dgg`, … (`d` asks before moving to trash) |
| `p` | paste (copy or move); cut into the same directory or into a subtree is rejected |
| `.` | repeat the last trash, cut or paste |
| `u`, `ctrl+r` | undo, redo |
| `space`, `A`, `Esc` | toggle one, toggle all, clear selection (selection persists across directories) |
| `a` | create a file, or a directory when the name ends with `/`; nested paths work, and a duplicate name picks the next `name(1).ext` |
| `shift+left/right` | seek a video preview back / forward 5 seconds |
| `!` | play the hovered video with `mpv` |
| `r` | rename; if the target exists, asks before overwriting |
| `e`, `E` | open the file, or the current directory, in `editor` / `$EDITOR` |
| `D` | delete permanently after confirmation (no undo) |
| `P` | pin / unpin the current directory |
| `/`, `n`, `N` | search |
| `g/` | fuzzy-filter the panel (also `:filter <text>`); `Esc` clears it |
| `tt`, `ctrl+t` | new tab in the current directory |
| `1`–`9`, `[` / `]` | switch tab by number (with 2+ tabs) / previous / next tab |
| `{` / `}` | swap tab with the previous / next tab |
| `t c` | close the tab (quits when it is the last tab) |
| `ctrl+c` | close the current panel, then the tab; quits after the last tab |
| `t r` | rename the tab (`:tabrename <name>`) |
| `:plugin [name] [args]` | run a Lua plugin, or list plugins |
| `:` | command line: built-in commands (`:cd`, `:open`, `:split`, `:sort`, `:filter`, `:mkdir`, `:touch`, `:e`, `:hidden`, `:pwd`, `:help`, `:q`, `:!cmd`); any other input runs in the shell |
| `>` | SPF prompt: `open <path>`, `split`, or `cd <path>`; paths can be quoted or escaped, and `${VAR}` / `$(cmd)` substitutions work; other input shows an error; stays open after success unless `shell_close_on_success = true`. In an empty prompt, `:` and `>` switch between shell and SPF modes |
| `Enter`, `o` | open the hovered directory or file: text files open in the editor inside the terminal (`editor`, `$VISUAL`, `$EDITOR`, else `nvim`/`vim`/`vi`/`nano`), terminal programs from `[open_with]` run on top of zenithfile, and other files use `[open_with]` or `xdg-open` |
| `y`, `x` | yank / cut the selection and copy the paths to the system clipboard at once |
| `X` | clear the clipboard (also `:clipboard`, `:clear`, or bind `clear_clipboard` in `hotkeys.toml`) |
| `R` | reverse sort |
| `m s/p/m/o/n` | linemode: size, permissions, modified time, owner, none |
| `Tab` | file info spotter like Yazi (`j`/`k` move, `h`/`l` previous/next file, `y` copy line, `cc` copy value, `Tab`/`Esc` close); includes inode, links, birth time and MIME type |
| `I`, `ctrl+m` | metadata for the hovered file |
| `shift+O` | open with a chosen program (from `[open_with]`, desktop apps, or `xdg-open`; type to filter, `ctrl+s` sets the default for that file extension in zenithfile and, for desktop apps, the system-wide default with `xdg-mime`) |
| `ctrl+d` | focus the metadata footer (`j`/`k` scroll, `Esc` return); disabled when the footer is hidden |
| `s`, `z`, `Z` | fd finder modal, zoxide modal, interactive fzf search fed by fd |
| `ctrl+a`, `ctrl+e` | zip the selection, extract the focused archive |
| `shift+Tab`, `t]` / `t[` | previous / next / previous panel (`Tab` is the file info spotter) |
| `ctrl+n` / `ctrl+w` | new / close panel (up to 10 panels) |
| `ctrl+p` | focus the process footer (`j`/`k` browse, `Esc` return), even with no processes running |
| `ctrl+s` | focus the sidebar and go back (`/` filters directories, `r` renames a pinned entry, `P` unpins, `Enter` visits, `Esc` returns) |
| `S` | search file contents with ripgrep (`rg`), like Yazi: type to filter, `Enter` reveals the match, `:rg <pattern>` opens it pre-filled |
| `ctrl+l` | refresh |
| mouse wheel | scroll the focused area (panels, sidebar, jobs, modals) |
| `Shift+↑/↓` | extend selection up/down |
| input editing | `←`/`→`, `Home`/`End`, `Delete`, `ctrl+a/e/u/k/w` |
| `q`, `Q` | quit; `Q` leaves the shell in the current directory (use a wrapper from `contrib/`), `q` stays put (background jobs ask first) |
| `?` | help overlay (`/` fuzzy-search the entries, `q`/`Esc` close) |

### Yazi-style prefixes

| Prefix | Keys |
| --- | --- |
| `g` | `gg` top, `gh` home, `gc` `~/.config`, `gd` `~/Downloads`, `gp` `~/Pictures`, `gv` `~/Videos`, `gt` Trash, `gT` `/tmp`, `gr` `/`, `gf` follow symlink, `g<space>`/`go` subdirectory picker, `g/` fuzzy-filter the panel, `g.` hidden files |
| `c` | `cc` path, `cd` directory, `cf` filename, `cn` name without extension, `cw` cwd, `cC` file URL, `cD` directory URL |
| `t` | `tt` new tab, `tc` close tab, `tr` rename tab, `tn` new panel, `tw` close panel, `t]`/`tl` next panel, `t[`/`th` previous panel |
| `,` | `,a` name, `,s` size, `,m` time, `,e` extension, `,n` natural, uppercase for reverse, `,r` reverse |
| `m` | `ms` size, `mp` permissions, `mm` modified time, `mo` owner, `mn` none |

Every prefix shows a which-key menu with its available keys. Copied text goes to
`wl-copy`, `xclip` or `xsel` when available, and falls back to OSC 52. The hidden-file and footer toggles persist in Zenithfile's own
`toggleDotFile` and `toggleFooter` files.

## Command line

```sh
zenithfile [PATH]...                 # one panel per path; a file selects itself
zenithfile --chooser-file FILE       # e/E write the selection to FILE and quit
zenithfile --cwd-file FILE           # Q writes the focused directory to FILE
zenithfile --print-last-dir          # print the focused directory on exit
zenithfile path-list                 # config, data and state paths
zenithfile path-list --lastdir-file  # the lastdir file used by cd-on-quit
zenithfile --config-file FILE        # use another config.toml
zenithfile --hotkey-file FILE        # use another hotkeys.toml
zenithfile --with-config-override debug=true   # repeatable KEY=VALUE overrides
zenithfile --fix-hotkeys             # append missing default hotkeys
zenithfile --fix-config-file         # append missing config fields
zenithfile --update                  # download the newest release and replace this binary
```

`--update` downloads the newest release archive for this platform (Linux x86_64
or aarch64), checks its SHA-256 checksum, and replaces the running binary. It
needs `curl` (or `wget`) and `tar`, and the binary's directory must be writable.
When the newest release is already installed it prints that and exits 0.
`--update` needs a published GitHub release with a `zenithfile-<target>.tar.gz`
archive and its `.sha256` file. If no release exists yet, update from a checkout
with `git pull && cargo build --release`.

`Q` also writes `cd '<directory>'` to the lastdir state file in
`~/.local/state/zenithfile`.

## License

MIT. See [LICENSE](LICENSE).
