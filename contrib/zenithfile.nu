# Nushell wrapper for Zenithfile with cd-on-quit (Shift+Q).
#
# Install:
#     cp contrib/zenithfile.nu ~/.config/nushell/zenithfile.nu
#     echo 'source ~/.config/nushell/zenithfile.nu' >> ~/.config/nushell/config.nu
#
# Put the zenithfile binary on PATH, then run `zenithfile`.
def --env zenithfile [...args: string] {
    let cwd_file = (mktemp -t "zenithfile-cwd.XXXXXX")
    mut passthrough = false

    # tmux drops graphics protocols unless passthrough is enabled. Turn it on
    # for this pane only, and restore the previous value on exit.
    if (($env.TMUX? | default "") | is-not-empty) {
        let current = (^tmux display -p '#{allow-passthrough}' | complete | get stdout | str trim)
        if $current == "off" {
            if (^tmux set -p allow-passthrough on | complete | get exit_code) == 0 {
                $passthrough = true
            }
        }
    }

    ^zenithfile --cwd-file $cwd_file ...$args
    let code = $env.LAST_EXIT_CODE

    if $passthrough {
        ^tmux set -pu allow-passthrough | complete | ignore
    }

    if ($cwd_file | path exists) {
        let target = (open --raw $cwd_file | str trim)
        if ($target | is-not-empty) {
            cd $target
        }
        rm --force $cwd_file
    }
    $code
}
