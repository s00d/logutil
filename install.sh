#!/bin/sh
# Installs or updates logutil from the latest release, on macOS, Linux and FreeBSD:
#
#   curl -fsSL https://raw.githubusercontent.com/s00d/logutil/main/install.sh | sh
#
# An installed logutil is updated where it is. A new one goes to ~/.local/bin (root: /usr/local/bin) or to $LOGUTIL_DIR.
set -eu

fail() {
    echo "logutil: $*" >&2
    exit 1
}

fetch() {
    if command -v curl >/dev/null; then
        curl -fsSL -o "$2" "$1"
    elif command -v wget >/dev/null; then
        wget -q -O "$2" "$1"
    else
        fail "curl or wget is needed"
    fi
}

# Names of the release files that may run here, the best first. The musl ones need nothing from the system.
targets() {
    case "$(uname -s) $(uname -m)" in
        "Darwin arm64") echo aarch64-apple-darwin ;;
        # a terminal under Rosetta calls Apple silicon x86_64
        "Darwin x86_64") if [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then echo aarch64-apple-darwin; else echo x86_64-apple-darwin; fi ;;
        "Linux x86_64") echo x86_64-unknown-linux-gnu i686-unknown-linux-musl ;;
        "Linux i"?86) echo i686-unknown-linux-musl ;;
        "Linux aarch64" | "Linux arm64") echo aarch64-unknown-linux-gnu arm-unknown-linux-musleabi ;;
        "Linux arm"*) echo arm-unknown-linux-musleabi ;;
        "Linux riscv64") echo riscv64gc-unknown-linux-gnu ;;
        "Linux ppc") echo powerpc-unknown-linux-gnu ;;
        "Linux ppc64") echo powerpc64-unknown-linux-gnu ;;
        "Linux ppc64le") echo powerpc64le-unknown-linux-gnu ;;
        "Linux s390x") echo s390x-unknown-linux-gnu ;;
        "FreeBSD amd64" | "FreeBSD x86_64") echo x86_64-unknown-freebsd ;;
        MINGW* | MSYS* | CYGWIN*) fail "on Windows run in PowerShell: irm https://raw.githubusercontent.com/s00d/logutil/main/install.ps1 | iex" ;;
        *) fail "no ready file for $(uname -s) $(uname -m), build it: cargo install --git https://github.com/s00d/logutil" ;;
    esac
}

# Makes the command visible in new terminals.
add_to_path() {
    line="export PATH=\"$1:\$PATH\""
    case "${SHELL:-}" in
        */zsh) profile="${ZDOTDIR:-$HOME}/.zshrc" ;;
        */bash) if [ "$(uname -s)" = Darwin ]; then profile="$HOME/.bash_profile"; else profile="$HOME/.bashrc"; fi ;;
        */fish) profile="$HOME/.config/fish/conf.d/logutil.fish" line="fish_add_path \"$1\"" ;;
        *) profile="$HOME/.profile" ;;
    esac
    if ! grep -qsF "$line" "$profile"; then
        mkdir -p "$(dirname "$profile")"
        printf '\n%s\n' "$line" >>"$profile"
    fi
    echo "$1 is added to PATH in $profile: open a new terminal, or run now: $line"
}

main() {
    names=$(targets)
    old=$(command -v logutil || true)
    if [ -n "${LOGUTIL_DIR:-}" ]; then
        dir=$LOGUTIL_DIR
    elif [ -x "$old" ]; then
        dir=$(dirname "$old")
    elif [ "$(id -u)" = 0 ]; then
        dir=/usr/local/bin
    else
        dir=$HOME/.local/bin
    fi
    was=$("$dir/logutil" --version 2>/dev/null || true)

    # not in /tmp: programs may be forbidden to run from there
    new=$(mktemp "$HOME/.logutil.XXXXXX")
    trap 'rm -f "$new"' EXIT
    trap 'exit 1' HUP INT TERM
    now=
    for name in $names; do
        fetch "https://github.com/s00d/logutil/releases/latest/download/logutil-$name" "$new" || fail "cannot download logutil-$name from the latest release"
        chmod 755 "$new"
        # the shell itself reports a crash of a wrong file, that is hidden too
        { now=$("$new" --version); } 2>/dev/null && break
        now=
    done
    [ -n "$now" ] || fail "the ready file does not run on this system, build it: cargo install --git https://github.com/s00d/logutil"

    as=
    mkdir -p "$dir" 2>/dev/null || true
    if [ ! -w "$dir" ]; then
        command -v sudo >/dev/null || fail "no right to write to $dir; choose another folder with LOGUTIL_DIR"
        echo "$dir needs the administrator's password"
        as=sudo
    fi
    $as mkdir -p "$dir"
    # a system folder holds files of the administrator, not of the user
    [ -z "$as" ] || $as chown 0:0 "$new"
    $as mv -f "$new" "$dir/logutil"

    if [ -z "$was" ]; then
        echo "$now is installed: $dir/logutil"
    elif [ "$was" = "$now" ]; then
        echo "$now is already the latest: $dir/logutil"
    else
        echo "$was is replaced with $now: $dir/logutil"
    fi
    case ":$PATH:" in
        *":$dir:"*) ;;
        *) add_to_path "$dir" ;;
    esac
}

# the whole file is read before anything is done: a broken download does nothing
main
