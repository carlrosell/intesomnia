<img src="assets/icon.svg" width="64" height="64" alt="">

# Intesomnia

A fast, native HTTP and GraphQL client in the spirit of Insomnia, written in
Rust with [GPUI Kit](https://gpui-kit.com). Runs on macOS and Linux.

![Intesomnia in dark mode, showing a GET request with query params and its JSON response](docs/screenshots/http-dark.png)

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
- **Responses**: status, time and size, pretty-printed and searchable JSON,
  headers, and body copying. HTML and images open in **Preview**. Switch to
  **Body** for HTML or SVG source. Raster images show their dimensions and
  can be copied at the original resolution.
- **Native previews on macOS and Linux** use WebKit to display the response without
  resending the request. HTML can load stylesheets, fonts, and images from
  the final URL’s origin. Each preview uses a temporary session with page
  JavaScript, form submissions, and navigation disabled. If WebKit is
  unavailable, images and formatted HTML render locally without external assets.
- **Environment**: variables used as `{{ name }}` in URLs, params, headers,
  bodies and auth.
- **Copy as cURL** from the request context menu, to share a request back.
- Everything is saved automatically.
- **MCP server**: AI agents can list, edit and send your requests (see below).
- **Updates**: checks GitHub once a day; installs in place on Mac.

![Intesomnia in light mode, showing a GraphQL query with variables and its response](docs/screenshots/graphql-light.png)

## Download

Get the [latest release](https://github.com/carlrosell/intesomnia/releases/latest).

- **macOS** (Apple Silicon): unzip `Intesomnia-<version>-macos-arm64.zip` and
  drag **Intesomnia** into Applications. It is signed and notarized, so macOS
  only asks once to confirm opening an app from the internet.
- **Linux** (x86_64 and arm64, glibc 2.35 or newer, X11 or Wayland): extract
  `Intesomnia-<version>-linux-<arch>.tar.gz` and run `./install.sh` inside it,
  without sudo. For styled HTML, install the [WebKitGTK runtime](#linux).
  `./install.sh --remove` uninstalls and keeps your workspace.

### Updates

Intesomnia checks GitHub for a new release once a day when it starts. When one
is out, an **Update to X.Y.Z** button appears in the title bar. On a Mac,
**Install and restart** downloads the update, checks that it is signed by the
same developer, replaces the app and reopens it with your workspace as it was.
On Linux, **Download** opens the release page; install it as above.
**Intesomnia → Check for Updates…** checks now, and the dialog's **Check every
day** box turns the daily check off. The check only asks GitHub for the latest
release; nothing about you or your requests is sent.

## Build and run

Install Rust from <https://rustup.rs>, then:

### macOS

```sh
xcode-select --install   # once, for the compiler and SDK
cargo run --release
```

### Linux

For native previews, install WebKitGTK 4.1 (2.40 or newer) and the system
Python 3 bindings for GTK 3 and Cairo. The app runs an offscreen WebKit view
in a separate process and displays its viewport in the response panel. Scroll
and resize work on both X11 and Wayland. The helper is included in the binary.

- Debian / Ubuntu: `sudo apt install gir1.2-webkit2-4.1 python3-gi-cairo`
- Fedora: `sudo dnf install webkit2gtk4.1 python3-gobject python3-cairo`

To build from source on Debian / Ubuntu:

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
one archive and its SHA-256 file as an Actions artifact. When a release is
published, CI also attaches the Linux packages to it (see
[Release](#release)). Extract the outer Actions download first. From the directory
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

### Release

#### GitHub Actions

Run [Release](https://github.com/carlrosell/intesomnia/actions/workflows/release.yml)
from `main`. It tests and packages all three platforms, signs and notarizes
the Apple Silicon app, then publishes the archives and SHA-256 files together.
Only the publish job has write access. No personal GitHub token is needed.

**One-time setup**

In **Settings → Environments**, create `release` and restrict deployment to
the `main` branch. Add these four **environment secrets** there. Repository
Actions secrets also work, but environment secrets limit access to the signing job
when used with branch restrictions. Keep the signing materials out of Git.

| Secret | Value |
| --- | --- |
| `MACOS_CERTIFICATE_BASE64` | Base64 of a password-protected .p12 containing the Developer ID Application certificate and its private key for team `8JSX675783`. |
| `MACOS_CERTIFICATE_PASSWORD` | The password chosen when exporting the .p12. |
| `APPLE_ID` | Apple Account email with notarization access for that team. |
| `APPLE_APP_SPECIFIC_PASSWORD` | An [app-specific password](https://account.apple.com/) for notarization. Never use your account password. |

On the signing Mac, open **Keychain Access → My Certificates**, select the
Developer ID Application identity with its private key, and export it as a
password-protected .p12. Copy the encoded value with
`base64 -i /path/to/DeveloperID.p12 | pbcopy`. Paste it into the secret field,
then clear the clipboard. Keep the export secure.

**Publish a version**

1. Merge the Cargo version bump, updated lockfile and nonempty release notes
   at `docs/releases/vX.Y.Z.md`. Leave the tag uncreated.
2. Select **Actions → Release → Run workflow**, choose `main`, and enter the
   version without the v, for example `0.2.0`. Approve the environment if needed.
3. Check the [release](https://github.com/carlrosell/intesomnia/releases) for
   one Mac zip, two Linux archives and their three checksums. If main moves
   before publication, start a new run from the latest main. If an upload
   fails, check for an existing tag or draft before retrying.

#### Local alternative

Releases are cut from an Apple Silicon Mac, because the Mac app must carry the
Developer ID signature that in-app updates check for.

1. Create a notarytool profile once:
   `xcrun notarytool store-credentials intesomnia --apple-id <email> --team-id 8JSX675783`
2. Bump `version` in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and
   merge it to main as `chore: release X.Y.Z`.
3. On an up-to-date, clean `main`, write the release notes to a file and run
   `./release.sh notes.md`.

The script builds, signs, notarizes and staples the app, tags `vX.Y.Z` and
creates the GitHub release with the Mac zip. Publishing the release starts CI,
which builds the Linux packages from the tag and attaches them. Installed Macs
offer the update at their next daily check.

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

## Organize requests

Click the folder icon beside **Requests** to create a folder. Drag a request,
a selection, or a folder onto another folder to move it. Drop on **Move to
top level** above the list to move it out. Right-click a folder to rename it,
create a subfolder, or remove it while keeping its contents.

Use ⌘-click on macOS or Ctrl-click on Linux to toggle individual requests.
Shift-click selects a range. With the list focused, ⌘/Ctrl A selects all
visible requests. Click **Delete** and confirm to remove the selection.
Filtering or collapsing a folder excludes hidden requests from the selection.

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
`INTESOMNIA_SCREENSHOT_DELAY_MS` to wait longer before capturing,
`INTESOMNIA_SCREENSHOT_DIALOG=agents|update` to open a dialog, and set
`INTESOMNIA_DATA_DIR` to a scratch directory to keep your own workspace out of
it.

Bundled fonts in `assets/fonts` (Instrument Sans, IBM Plex Sans, Lilex) are
licensed under the SIL Open Font License; see the license files next to them.

To test updates without publishing anything, point the app at a local release
file: `INTESOMNIA_UPDATE_URL=file:///path/latest.json` (which also allows
`file://` asset URLs), `INTESOMNIA_TEST_VERSION=0.0.1` to look older, and
`INTESOMNIA_TEST_UPDATE=check|manual|install` to check, or install, at launch.
