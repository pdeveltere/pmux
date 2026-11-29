# Grammar distribution

How pmux gets tree-sitter grammars to users, what else exists, and what to do next.
Investigated 2026-11-29; numbers measured on an Apple M4.

## Today

- Grammars outside the binary live in `~/.pmux/languages/<name>/` (`PMUX_LANGUAGES_DIR` overrides):
  `language.toml`, `grammar.dylib`/`.so` (loaded with `dlopen`), `highlights.scm`, optional
  `injections.scm`. Only JSON and TOML are compiled in.
- Three ways in: the editor's install offer or `pmux language install <name>` (prebuilt pack),
  `pmux language add <repo|dir>` (built from source with the system C compiler), or a folder by hand.
- Prebuilt packs are assets of release `languages-1` of the pmux repo. `assets/languages/registry.toml` lists 20
  languages; `assets/languages/hashes.toml` pins each pack's SHA-256 and is compiled into the binary
  (`include_str!`), so a swapped asset is refused.
- Gaps: packs exist for **macOS only** (no `[linux]` hashes); grammars are pinned to **tags**, which can
  move; and grammar packs clutter the pmux repo's releases.

## Is there a standard or a host?

No standard for prebuilt grammars. What exists:

| Source | What it ships | Fit |
|---|---|---|
| Official grammar releases (`tree-sitter/workflows`) | `tree-sitter-<lang>.wasm` + source tarball per release (verified for rust, python, js, ts, go, c, cpp). No native libraries | Good if pmux loads WASM |
| [tree-sitter-language-pack](https://github.com/xberg-io/tree-sitter-language-pack) | Native parsers for 6 targets, ~300 languages, `parsers.json` with SHA-256s | All-in-one 21–25 MB archive per platform, fast-moving third party |
| [Emacs tree-sitter-langs](https://github.com/emacs-tree-sitter/tree-sitter-langs) | Native bundles, 3 OSes, x86_64 only | Emacs-specific queries |
| npm wasm packs (`@sourcegraph/tree-sitter-wasms`, `tree-sitter-wasm`) | `.wasm` | Mirrors of upstream |

Neovim and Helix compile grammars on the user's machine; Zed builds them to WASM in its extension
registry. Their queries use editor-specific capture names. The closest thing to a standard is upstream
`.wasm` releases plus each grammar repo's `tree-sitter.json` (file types, query paths).

## Why Zed uses WASM

Zed's extension marketplace accepts grammars from anyone, so it runs them sandboxed in wasmtime, which
it already embeds for extensions. One `.wasm` covers every platform and needs no compiler on the user's
machine. Only the lexer runs in WASM: tree-sitter copies the parse tables into native memory and runs
the parse loop natively, which keeps the slowdown small.

## Measurements

Test crates with pmux's release profile (`opt-level = 3`, fat LTO, `codegen-units = 1`, stripped),
tree-sitter 0.27.2, wasmtime 48.0.8, wasmi 2.0.4. Speed: `src/editor.rs` ×10 (386 KB), grammar
`tree-sitter-rust` v0.24.2, native crate vs its upstream `.wasm`, mean of 10 parses.

### Binary size

| Build | Size | Added |
|---|---|---|
| pmux today | 7.31 MB | — |
| tree-sitter, native only | 0.86 MB | baseline |
| tree-sitter + `wasm` feature, used | 6.72 MB | **+5.9 MB** (pmux ≈ 13.2 MB) |
| wasmtime runtime-only + Pulley | 6.08 MB | +5.8 MB |
| wasmtime + Cranelift | 6.29 MB | +6.0 MB |
| wasmi | 1.93 MB | +1.6 MB |

Building pmux with the `wasm` feature but never calling it adds only 0.3 MB: LTO drops wasmtime. The
cold build took 200 s, and wasmtime 48 needs rustc ≥ 1.95.

### Speed (Rust grammar, 386 KB file)

| | Native | WASM (wasmtime + Cranelift) |
|---|---|---|
| Full parse | 25.3–28.8 ms | 36.6–36.8 ms (**1.45×**) |
| Grammar load | ~0 | 10–20 ms, once |
| Peak memory | 19 MB | 36 MB |
| Tiny file | 4.7 µs | 3.3 µs |

Normal 1–4 KB files stay under a millisecond either way; edits reparse incrementally.

### Grammar file sizes (upstream `.wasm`)

rust 1.1 MB (native `.dylib`: 2.2 MB), python 0.45, javascript 0.40, go 0.21, c 0.63,
typescript / tsx 1.4 each, cpp 3.4.

## Options

| # | Approach | Binary added | Full parse (386 KB) | Load | Sandboxed | Platforms | Work | Upkeep |
|---|---|---|---|---|---|---|---|---|
| 1 | Native, pmux repo releases (today) | 0 | 25–29 ms | ~0 | no | macOS only | done | pack + hash per platform |
| 2 | Native, separate `pmux-languages` repo | 0 | 25–29 ms | ~0 | no | CI matrix | small | same, out of the pmux repo |
| 3 | Native, user compiles (`language add`) | 0 | 25–29 ms | compile once | no | all | done | needs a C compiler |
| 4 | Native, tree-sitter-language-pack | 0 | 25–29 ms | ~0 | no | 6 targets | small | third-party trust, big bundles |
| 5 | WASM, stock tree-sitter + wasmtime | +5.9 MB | 37 ms | 10–20 ms | yes | all, one file | small | none, upstream `.wasm` |
| 6 | WASM, wasmtime runtime + Pulley, `.cwasm` from CI | +5.8 MB | est. 100–250 ms | ~0 | yes | all, one file | medium (fork tree-sitter's `wasm_store.c`) | re-publish every wasmtime bump |
| 7 | WASM, wasmi | +1.6 MB | est. 100–300 ms | ~1 ms | yes | all, one file | large (rewrite ~1,800 lines of C) | own the rewrite |
| A | Native in a sandboxed helper process (Seatbelt / seccomp + Landlock) | ~0 | native + IPC | process spawn | yes (OS) | per-OS profile | medium-high (edit/span IPC) | sandbox profiles |
| B | wasm2c / RLBox: WASM → C → native, software-bounded memory | ~KB | est. 1.1–1.3× native | ~0 | yes (memory) | per-platform builds | medium (glue) | build pipeline |
| C | Native, only tree-sitter-generated code (no hand-written `scanner.c`) | 0 | native | ~0 | partly | — | low | excludes rust, python, js, markdown |
| D | Signed registry (ed25519 key in pmux) instead of compiled-in hashes | ~0 | native | ~0 | no (provenance) | — | low | key management |

"est." rows are not measured: wiring them into tree-sitter needs the fork or rewrite.

## Security

Native grammars run inside pmux with the user's rights, and pmux sees every terminal: a bad grammar can
read files and keys, terminal contents and keystrokes, and use the network.

| Risk | Native + compiled-in hashes | WASM |
|---|---|---|
| Swapped release asset | blocked | blocked / contained |
| Compromised upstream grammar, packed by us | **not blocked** | contained |
| Crafted file triggers a bug in a C scanner | **not blocked** (code execution) | contained (wrong highlights) |
| Scanner loops forever | hangs the thread | hangs too, unless wasmtime epoch interruption is on |
| Runtime bug | — | wasmtime: rare, fuzzed, audited |

Option 2 stays as safe as today only if the hashes remain compiled into pmux. Fetching them at runtime
from the grammar repo would make that repo a path to native code on every machine.

## Recommendation

1. **Now: option 2 for the curated list.** Move `registry.toml`, `hashes.toml` and pack building to a
   `pmux-languages` repo whose CI builds macOS (arm64, x86_64) and Linux (x86_64, arm64) packs and
   publishes them there. Keep the hashes compiled into pmux (copied in per pmux release), pin grammars
   to commit SHAs instead of tags, and prefer `tree-sitter`-org grammars. Native speed, 0 MB, fixes
   Linux, and the pmux repo loses the packs.
2. **When arbitrary user grammars matter: option 5 for those only.** `pmux language add` becomes the
   path that installs upstream `.wasm` (no compiler needed) and runs it under wasmtime with epoch
   interruption; curated grammars stay native. Today's native `language add` is the one unsandboxed
   path for untrusted code, so this is where WASM pays off. Gate wasmtime behind a cargo feature if
   the +5.9 MB matters.
3. **Skip 6** (no size win, most upkeep). Revisit **A** only if WASM's speed or size proves a problem,
   and **7** only if binary size beats parse speed.

## Reproducing

The test crates were throwaway (`base`, `ts`, `tswasm`, `tsn`, `wasmi`, `wtrt`, `wtfull` in one
workspace with the profile above). The core of the WASM benchmark:

```rust
use tree_sitter::{Parser, WasmStore, wasmtime::Engine};
let engine = Engine::default();
let mut store = WasmStore::new(&engine)?;
let lang = store.load_language("rust", &std::fs::read("tree-sitter-rust.wasm")?)?;
let mut p = Parser::new();
p.set_wasm_store(store)?;
p.set_language(&lang)?;
p.parse(&source, None);
```

Build with `cargo +1.96.1 build --release`; the native baseline swaps in `tree_sitter_rust::LANGUAGE`.
