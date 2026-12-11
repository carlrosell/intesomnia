# Shared by the two native packaging scripts, from the repository root.
set -euo pipefail

die() { echo "$*" >&2; exit 1; }

case "$(uname -m)" in
    x86_64) arch=x86_64 ;;
    arm64|aarch64) arch=arm64 ;;
    *) die "Unsupported architecture: $(uname -m)" ;;
esac

package=$(cargo metadata --locked --format-version 1 --no-deps |
    jq -ce '.packages[] | select(.name == "intesomnia")')
version=$(jq -er '.version' <<<"$package")
name=$(jq -er '.metadata.bundle.name' <<<"$package")

mkdir -p dist
work=$(mktemp -d "$PWD/dist/.package.XXXXXXXX")
trap 'rm -rf "$work"' EXIT

build_release() {
    # Use Cargo's actual output path, including any custom target directory.
    binary=$(cargo build --release --locked --bin intesomnia --message-format=json-render-diagnostics |
        jq -r 'select(.reason == "compiler-artifact" and .target.name == "intesomnia" and .executable) | .executable')
    [[ -x "$binary" ]] || die "Missing release executable: $binary"
}

finish() {
    local archive=$1
    (cd "$work" && shasum -a 256 "$archive" > "$archive.sha256")
    mv "$work/$archive" "$work/$archive.sha256" dist/
    (cd dist && shasum -a 256 -c "$archive.sha256")
    echo "Created dist/$archive"
    if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
        echo "archive=$archive" >> "$GITHUB_OUTPUT"
        echo "name=$base" >> "$GITHUB_OUTPUT"
    fi
}
