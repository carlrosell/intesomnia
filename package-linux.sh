#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
source packaging/common.sh
[[ $(uname -s) == Linux ]] || die "Run this script on Linux."

build_release
base="$name-$version-linux-$arch"
dir="$work/$base"
mkdir "$dir"
install -m 755 "$binary" "$dir/intesomnia"
machine=$(LC_ALL=C readelf -h "$dir/intesomnia" | awk '/Machine:/ { print $NF }')
case "$arch:$machine" in
    x86_64:X86-64|arm64:AArch64) ;;
    *) die "Expected a native $arch executable, got $machine" ;;
esac
strip "$dir/intesomnia"
install -m 755 packaging/install.sh "$dir/"
install -m 644 packaging/intesomnia.desktop assets/fonts/LICENSE-*.txt "$dir/"
install -m 644 assets/icon.svg "$dir/intesomnia.svg"
tar -C "$work" -czf "$work/$base.tar.gz" "$base"

# Test what users actually unpack, with an isolated home and data directory.
mkdir "$work/test"
tar -xzf "$work/$base.tar.gz" -C "$work/test"
(
    cd "$work/test/$base"
    export HOME="$work/test/home with spaces"
    export XDG_DATA_HOME="$HOME/custom data"
    bin="$HOME/.local/bin/intesomnia"
    entry="$XDG_DATA_HOME/applications/intesomnia.desktop"
    icon="$XDG_DATA_HOME/icons/hicolor/scalable/apps/intesomnia.svg"
    docs="$XDG_DATA_HOME/doc/intesomnia"
    workspace="$XDG_DATA_HOME/intesomnia/workspace.json"
    mkdir -p "$(dirname "$workspace")"
    echo keep > "$workspace"
    ./install.sh
    ./install.sh
    [[ -x "$bin" && -s "$icon" && -s "$docs/LICENSE-IBMPlexSans.txt" && -s "$docs/LICENSE-InstrumentSans.txt" && -s "$docs/LICENSE-Lilex.txt" ]]
    desktop-file-validate "$entry"
    grep -Fxq "Exec=\"$bin\"" "$entry"
    libs=$(LC_ALL=C ldd "$bin")
    [[ "$libs" != *"not found"* ]] || die "$libs"
    ./install.sh --remove
    [[ ! -e "$bin" && ! -e "$entry" && ! -e "$icon" && ! -e "$docs/LICENSE-Lilex.txt" && ! -e "$docs/LICENSE-IBMPlexSans.txt" && ! -e "$docs/LICENSE-InstrumentSans.txt" ]]
    grep -Fxq keep "$workspace"
)
finish "$base.tar.gz"
