#!/usr/bin/env bash
# Install or update just for the current user. Never remove workspace data.
set -euo pipefail
cd "$(dirname "$0")"
bin="${HOME:?}/.local/bin/intesomnia"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
entry="$data/applications/intesomnia.desktop"
icon="$data/icons/hicolor/scalable/apps/intesomnia.svg"
docs="$data/doc/intesomnia"

case "${1:-}" in
    --remove)
        rm -f "$bin" "$entry" "$icon" "$docs/LICENSE-IBMPlexSans.txt" "$docs/LICENSE-InstrumentSans.txt" "$docs/LICENSE-Lilex.txt"
        echo "Removed Intesomnia. Your workspace was kept."
        exit 0 ;;
    "") ;;
    *) echo "Usage: ./install.sh [--remove]" >&2; exit 2 ;;
esac

mkdir -p "$(dirname "$bin")" "$(dirname "$entry")" "$(dirname "$icon")" "$docs"
# Replace the executable atomically, even when the previous copy is running.
tmp=$(mktemp "$bin.XXXXXXXX")
trap 'rm -f "$tmp"' EXIT
install -m 755 intesomnia "$tmp"
install -m 644 intesomnia.svg "$icon"
install -m 644 LICENSE-IBMPlexSans.txt LICENSE-InstrumentSans.txt LICENSE-Lilex.txt "$docs/"
# Quote the absolute path for desktop launchers that do not inherit PATH.
# Escape field codes and both layers of desktop entry escaping.
escaped=$(printf '%s' "$bin" | sed 's/\\/\\\\\\\\/g; s/["\x60$]/\\\\&/g; s/%/%%/g')
while IFS= read -r line; do
    case "$line" in
        Exec=*) printf 'Exec="%s"\n' "$escaped" ;;
        *) printf '%s\n' "$line" ;;
    esac
done < intesomnia.desktop > "$entry"
mv -f "$tmp" "$bin"
echo "Installed Intesomnia. Open it from your app menu or run $bin."
