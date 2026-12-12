# pmux

An agent-aware terminal multiplexer for macOS, written in Rust. A GPU-rendered window with a sidebar of
nested folders and git worktrees, where every pane can list, read and message the others, and reports its
state (working, waiting, idle, done) so you can see which agent needs you.

Terminals live in a background `pmux hold` process, so closing, crashing or rebuilding the window never kills
them. When a window of a newer pmux opens, the background pmux hands its terminals over to one of the new
build, so updating pmux doesn't kill them either.

## Install

Download `pmux-<version>-macos-arm64.zip` from the releases page, unzip it, and move `pmux.app` to
`/Applications`. The app is ad-hoc signed, not notarized, so macOS blocks the first launch. Clear the quarantine
flag once:

```sh
xattr -dr com.apple.quarantine /Applications/pmux.app
```

To use the CLI from your shell, link the binary into your `PATH`:

```sh
ln -s /Applications/pmux.app/Contents/MacOS/pmux /usr/local/bin/pmux
```

## Build from source

Needs Rust (stable) and Xcode command line tools (for `swift`, `sips`, `iconutil`, `codesign`).

```sh
tools/install-app.sh          # build and install /Applications/pmux.app
tools/dist.sh                 # build target/dist/pmux-<version>-macos-<arch>.zip to share
tools/lint.sh [--fix]         # rustfmt + clippy, warnings fail (CI runs this and `cargo test`)
```

## Usage

```
pmux                      open the pmux window
pmux ls                   list panes
pmux tree                 the folder tree / worktrees / panes
pmux read <pane> [n]      last n lines of a pane's screen
pmux send <pane> <text>   type text + Enter into a pane
pmux new [cmd...]         open a pane next to this one
pmux status <state>       set my state: working|waiting|idle|done|error|clear
pmux settings             open the settings tab (theme, fonts, prefix key)
pmux guide                how agents should use pmux
pmux help                 everything else, plus key bindings
```

Settings live in `~/.config/pmux/settings.toml` (⌘, opens them). Themes: pmux Dark and Light, a few
well-known palettes, and any Ghostty theme file in `~/.config/pmux/themes`, `~/.config/ghostty/themes` or
Ghostty itself; `[colors]` overrides single colours. `[keys]` and `[prefix_keys]` rebind shortcuts (the file
lists every command).

Run `pmux integration install claude` (or `opencode`) to let the agent report its session and folder, so it
resumes after restarts and its tab follows it into a worktree. Any other agent can do the same from its own
hook or plugin with `pmux agent cwd <dir>` and `pmux agent session <id>`; an agent without one still has its
process folder followed while it runs.

### Syntax highlighting

pmux ships only JSON and TOML highlighting. Other languages are installed on demand: open a file and
click **Install** in the bar above it, or use the command line:

```
pmux language ls                    installed and installable languages
pmux language install rust python   prebuilt grammars (checked against hashes pinned in pmux)
pmux language add <owner/repo|dir>  build any tree-sitter grammar from source (needs a C compiler)
```

They live in `~/.pmux/languages/<name>/`. The list is `assets/languages/registry.toml`.

## Credits

- File icons are generated from [Zed](https://github.com/zed-industries/zed)'s file icon set
  (`tools/zed_icons.py`).
- Syntax highlighting: [tree-sitter](https://github.com/tree-sitter/tree-sitter) grammars and their
  highlight queries (MIT), from the repos listed in `assets/languages/registry.toml`.
- Ideas from c11, cmux, tmux and Herdr.

## License

GPL-3.0-or-later. See `LICENSE`.
