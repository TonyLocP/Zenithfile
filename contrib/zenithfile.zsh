# Zsh wrapper for Zenithfile with cd-on-quit (Shift+Q).
#
# Install:
#     cp contrib/zenithfile.zsh ~/.config/zsh/zenithfile.zsh
#     echo 'source ~/.config/zsh/zenithfile.zsh' >> ~/.config/zsh/.zshrc
#
# Put the zenithfile binary on PATH, then run `zenithfile`.
zenithfile() {
  local bin cwd_file code tmux_passthrough=0
  bin=$(whence -p zenithfile) || {
    print -u2 "zenithfile: binary not found on PATH"
    return 1
  }
  cwd_file=$(mktemp) || return

  # tmux drops graphics protocols unless passthrough is enabled. Turn it on
  # for this pane only, and restore the previous value on exit.
  if [[ -n $TMUX ]]; then
    local current
    current=$(tmux display -p '#{allow-passthrough}' 2>/dev/null)
    if [[ $current == off ]] && tmux set -p allow-passthrough on 2>/dev/null; then
      tmux_passthrough=1
    fi
  fi

  "$bin" --cwd-file "$cwd_file" "$@"
  code=$?

  if (( tmux_passthrough )); then
    tmux set -pu allow-passthrough 2>/dev/null
  fi

  if [[ -s $cwd_file ]]; then
    builtin cd -- "$(<"$cwd_file")"
  fi
  rm -f -- "$cwd_file"
  return $code
}
