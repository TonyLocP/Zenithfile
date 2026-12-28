# Run Infiniteifle and change the shell directory when you quit with Shift+Q.
#
# Install: copy this file to ~/.config/fish/functions/infiniteifle.fish
# Then run `infiniteifle` with the binary on PATH.
function infiniteifle --description 'Infiniteifle with cd-on-quit (Shift+Q changes the shell directory)'
    set -l bin (command -s infiniteifle)
    if test -z "$bin"
        echo "infiniteifle: binary not found on PATH" >&2
        return 1
    end
    set -l lastdir (command $bin --lastdir-file 2>/dev/null | string trim)
    command $bin $argv
    # Q writes `cd '<dir>'` to lastdir; plain q removes the file so we stay put.
    if test -n "$lastdir"; and test -f "$lastdir"
        source $lastdir
    end
end
