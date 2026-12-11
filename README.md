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

## Build and run

Install Rust from <https://rustup.rs>, then:

### macOS

```sh
xcode-select --install   # once, for the compiler and SDK
cargo run --release
```

To get an `Intesomnia.app` you can drag into Applications:

```sh
cargo install cargo-bundle
cargo bundle --release   # target/release/bundle/osx/Intesomnia.app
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

Bundled fonts in `assets/fonts` (IBM Plex Sans, Lilex) are licensed under the
SIL Open Font License; see the license files next to them.
