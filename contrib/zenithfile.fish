# Fish wrapper for Zenithfile with cd-on-quit (Shift+Q).
#
# Install:
#     cp contrib/zenithfile.fish ~/.config/fish/functions/zenithfile.fish
#
# Put the zenithfile binary on PATH, then run `zenithfile`.
function zenithfile --description 'Zenithfile with cd-on-quit (Shift+Q changes the shell directory)' --wraps=zenithfile
    set -l bin (command -s zenithfile)
    if test -z "$bin"
        echo "zenithfile: binary not found on PATH" >&2
        return 1
    end

    set -l cwd_file (mktemp)
    or return

    # tmux drops graphics protocols unless passthrough is enabled. Turn it on
    # for this pane only, and restore the previous value on exit.
    set -l tmux_passthrough 0
    if test -n "$TMUX"
        set -l current (tmux display -p '#{allow-passthrough}' 2>/dev/null)
        if test "$current" = off
            if tmux set -p allow-passthrough on 2>/dev/null
                set tmux_passthrough 1
            end
        end
    end

    command "$bin" --cwd-file "$cwd_file" $argv
    set -l exit_status $status

    if test $tmux_passthrough -eq 1
        tmux set -pu allow-passthrough 2>/dev/null
    end

    if test -s "$cwd_file"
        cd (cat "$cwd_file")
    end
    rm -f "$cwd_file"
    return $exit_status
end
