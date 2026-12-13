<img src="assets/icon.svg" width="64" height="64" alt="">

# Intesomnia

A fast, native HTTP and GraphQL client in the spirit of Insomnia, written in
Rust with [GPUI Kit](https://gpui-kit.com). Runs on macOS and Linux.

- **HTTP requests**: any method, URL with a synced Params table, headers,
  JSON / text / XML / form URL-encoded / multipart bodies, Bearer and Basic auth.
- **Paste a curl command**: in Chrome, Edge, Firefox or Safari dev tools,
  right-click a request → *Copy as cURL*, then paste it into the URL bar (it
  replaces the current request) or press <kbd>Ctrl/⌘ V</kbd> anywhere else (it
  creates a new request). Bash and Windows `cmd` formats both work, including
  `$'…'` strings, `^` escapes, `-b` cookies, `-u` auth, `-F` forms, `-G`,
  `--json` and `--data-urlencode`. A copied GraphQL request becomes a GraphQL
  request with its query, variables and operation name.
- **GraphQL**: query editor with syntax highlighting and schema-aware field
  completion, a variables editor, and a **Docs** panel that browses the schema
  from an introspection query (types, fields, arguments, enums, search, copy
  as SDL).
- **Responses**: status, time and size, pretty-printed and searchable JSON
  body, headers, copy body.
- **Environment**: variables used as `{{ name }}` in URLs, params, headers,
  bodies and auth.
- **Copy as cURL** from the request context menu, to share a request back.
- Everything is saved automatically.
- **MCP server**: AI agents can list, edit and send your requests (see below).

## Build and run

Install Rust from <https://rustup.rs>, then:

### macOS

```sh
xcode-select --install   # once, for the compiler and SDK
cargo run --release
```

### Linux

Debian / Ubuntu:

```sh
sudo apt install pkg-config clang libfontconfig-dev libfreetype-dev libwayland-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libzstd-dev libvulkan1
cargo run --release
```

Fedora: `sudo dnf install clang fontconfig-devel freetype-devel wayland-devel libxkbcommon-x11-devel libxcb-devel libzstd-devel vulkan-loader`.

GPUI renders with Vulkan, so a Vulkan driver must be installed (Mesa provides
one for Intel and AMD). Wayland and X11 are both supported.

## Packages

The [CI workflow](https://github.com/carlrosell/intesomnia/actions/workflows/ci.yml) tests and packages native
builds on pull requests, pushes to main and manual runs. Each job uploads
one archive and its SHA-256 file as an Actions artifact. No tag or release
is created. Extract the outer Actions download first. From the directory
containing the archive, run `shasum -a 256 -c *.sha256` to check the download.

- **macOS** — Unzip `Intesomnia-<version>-macos-<arch>.zip` and drag
  `Intesomnia.app` into Applications. CI builds are ad hoc signed for testing.
  macOS may block them because they are not notarized.
- **Linux** — Extract `Intesomnia-<version>-linux-<arch>.tar.gz` and run
  `./install.sh` inside the extracted folder without sudo. This installs
  `~/.local/bin/intesomnia`, a desktop entry, the SVG icon and font licenses.
  Run it again to upgrade or use `./install.sh --remove` to uninstall.
  Your workspace is preserved. The executable needs compatible system
  libraries and a Vulkan driver. Use `ldd ./intesomnia` to check linked
  libraries or build locally on older distributions.

### Package locally

Start with the build dependencies above. Both scripts run a locked Cargo
release build, read the version from Cargo metadata, verify a fresh extraction
and write the archive and checksum to `dist/`. Supported native architectures
are `arm64` and `x86_64`.

```sh
# Linux (Debian / Ubuntu)
sudo apt install jq binutils desktop-file-utils libdigest-sha-perl
./package-linux.sh

# macOS
brew install jq librsvg
./package-macos.sh    # also leaves dist/Intesomnia.app
```

By default the macOS script signs ad hoc and submits nothing to Apple.
For Developer ID signing, set `SIGN_IDENTITY` to a certificate in your
keychain. To also notarize and staple the ticket, first save credentials
with `xcrun notarytool store-credentials intesomnia`, then run the following command locally.

```sh
SIGN_IDENTITY="Developer ID Application: Example (TEAMID)" \
  NOTARIZE=1 NOTARY_PROFILE=intesomnia ./package-macos.sh
```

The script verifies the extracted app with `codesign` and, for notarized
builds, checks the ticket and Gatekeeper assessment. No signing credentials
are needed in CI.

## Use from AI agents (MCP)

`intesomnia mcp` runs a [Model Context Protocol](https://modelcontextprotocol.io)
server on stdio, so any MCP client (Claude Code, Codex, Cursor, Claude
Desktop, …) can use your workspace. Install the binary once:

```sh
cargo install --path .   # puts intesomnia in ~/.cargo/bin
```

The quickest setup: click **Connect agent** in the title bar, then **Copy
setup prompt**, and paste the prompt into your agent. It registers the server
itself. Or register it by hand:

```sh
claude mcp add --scope user intesomnia -- intesomnia mcp   # Claude Code
codex mcp add intesomnia -- intesomnia mcp                 # Codex
```

Or add it to any client's JSON config:

```json
{ "mcpServers": { "intesomnia": { "command": "intesomnia", "args": ["mcp"] } } }
```

| Tool | What it does |
| --- | --- |
| `list_requests`, `get_request` | Read saved requests |
| `create_request`, `update_request`, `delete_request` | Edit them, from fields or a curl command |
| `send_request` | Send a saved request, a curl command or a one-off request; returns status, timing, headers and body |
| `export_curl` | A saved request as a curl command |
| `get_environment`, `set_environment` | Read and change `{{ variables }}` |
| `graphql_schema` | Introspect a GraphQL API as SDL, or search its types and fields |

When the app is open, agent changes go through it and appear in the window
right away (over a socket in the data directory, readable only by you). When
it is closed, they are written to the workspace file.

## Shortcuts

<kbd>⌘</kbd> on macOS, <kbd>Ctrl</kbd> on Linux.

| Shortcut | Action |
| --- | --- |
| ⌘/Ctrl Enter | Send request (also works inside the body and query editors) |
| Enter in the URL bar | Send request |
| ⌘/Ctrl V (no text field focused) | New request from the curl command on the clipboard |
| ⌘/Ctrl I | Import from cURL dialog |
| ⌘/Ctrl N / ⌘/Ctrl Shift N | New HTTP / GraphQL request |
| ⌘/Ctrl D | Duplicate request |
| ⌘/Ctrl Shift C | Copy request as curl |
| ⌘/Ctrl L | Focus the URL bar |
| ⌘/Ctrl E | Environment variables |
| Ctrl Space | Complete GraphQL fields |
| ⌘/Ctrl F | Search in an editor or the response |
| ⌘/Ctrl Shift T | Toggle light and dark theme |

## Data

Requests, environment and settings are stored in
`~/Library/Application Support/intesomnia/workspace.json` (macOS) or
`~/.local/share/intesomnia/workspace.json` (Linux). Set
`INTESOMNIA_DATA_DIR` to use another directory.

## Development

```sh
cargo test    # curl parsing, request preparation, GraphQL schema handling
```

To render the window to a PNG without a visible screen (for design review),
build with the `screenshot` feature:

```sh
INTESOMNIA_SCREENSHOT=out.png cargo run --release --features screenshot
```

Add `INTESOMNIA_SCREENSHOT_SEND=1` to send the selected request first,
`INTESOMNIA_SCREENSHOT_DELAY_MS` to wait longer before capturing, and set
`INTESOMNIA_DATA_DIR` to a scratch directory to keep your own workspace out of
it.

Bundled fonts in `assets/fonts` (Instrument Sans, IBM Plex Sans, Lilex) are
licensed under the SIL Open Font License; see the license files next to them.
