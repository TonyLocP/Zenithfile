# superfile-rs

A vim-flavoured TUI file manager for Linux, inspired by
[superfile](https://github.com/yorukot/superfile).

- Superfile-style layout: sidebar + file panel + preview
- Reads existing `~/.config/superfile/config.toml` and themes
- Vim motions, counts, visual mode, operators, registers, marks, search and
  a `:` command line
- `z` zoxide navigation and `s` fd file finder modals
- Image previews rendered with [chafa](https://hpjansson.org/chafa/) when it is
  installed (optional; text previews work without it)

## Build

```sh
cargo build --release
./target/release/spf-rs
```

Release builds are size-tuned (`opt-level = "z"`, fat LTO, `panic = "abort"`,
symbol stripping) and use `lld` with ICF; see `.cargo/config.toml`.

Optional helpers used when present: `fd` (`s` finder), `zoxide` (`z`), `chafa`
(image previews), `xdg-open` (Enter on a file). `e` and `E` use `editor` from
`config.toml`, then `$EDITOR`, then `nano`; the terminal is suspended while the
editor runs.

## Keys

| Key | Action |
| --- | --- |
| `h j k l` | parent / down / up / enter |
| counts, `gg`, `G` | jump around |
| `ctrl+d/u`, `ctrl+f/b` | half-page / full-page |
| `ctrl+o`, `ctrl+i` | jump back / forward through directory history (`ctrl+n` also forward) |
| `J`, `K` | scroll the preview down / up |
| `f` | toggle the preview panel |
| `F` | toggle the panel footer |
| `v` | visual mode |
| `d` `y` `x` | operator-pending: `dd`, `yy`, `xx`, `d2j`, `dG`, `dgg`, … |
| `p` | paste (copy or move) |
| `.` | repeat the last trash, cut or paste |
| `u`, `ctrl+r` | undo, redo |
| `space`, `A`, `Esc` | toggle one, toggle all, clear selection |
| `a` | create a file, or a directory when the name ends with `/` |
| `r` | rename |
| `e`, `E` | open the file, or the current directory, in `editor` / `$EDITOR` |
| `D` | delete permanently (no undo) |
| `P` | pin / unpin the current directory |
| `/`, `n`, `N` | search |
| `:` | command line (`:cd`, `:sort`, `:mkdir`, `:touch`, `:e`, `:hidden`, `:pwd`, `:help`, `:q`) |
| `o`, `R` | cycle sort key, reverse sort |
| `m{a-z}`, `'{a-z}` | set / jump to mark |
| `"a`–`"z` | select register |
| `s`, `z` | fd finder, zoxide |
| `ctrl+a`, `ctrl+e` | zip the selection, extract the focused archive |
| `Tab` | focus sidebar |
| input editing | `←`/`→`, `Home`/`End`, `Delete`, `ctrl+a/e/u/k/w` |
| `?` | help overlay |
| `ctrl+l`, `q` | refresh, quit |

### Yazi-style prefixes

| Prefix | Keys |
| --- | --- |
| `g` | `gg` top, `gh` home, `gc` `~/.config`, `gd` `~/Downloads`, `gt` `/tmp`, `gr` `/`, `gf` follow symlink, `go`/`g<space>` go-to prompt, `g.` hidden files |
| `c` | `cc` path, `cd` directory, `cf` filename, `cn` name without extension, `cw` cwd, `cC` file URL, `cD` directory URL |

Copied text goes to `wl-copy`, `xclip` or `xsel` when available, and falls back
to OSC 52.

## License

MIT.
