//! Syntax highlighting with tree-sitter: language by file name, highlight queries, and spans per
//! line for the editor to color. Configurations compile once per language, on first use.
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

/// Capture names we color, most specific first where it matters. A capture like
/// `function.method.call` takes the longest of these that prefixes it.
pub const NAMES: &[&str] = &[
    "attribute",
    "boolean",
    "comment",
    "comment.doc",
    "constant",
    "constant.builtin",
    "constructor",
    "embedded",
    "escape",
    "function",
    "function.builtin",
    "function.macro",
    "function.method",
    "keyword",
    "label",
    "module",
    "number",
    "operator",
    "property",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "punctuation.special",
    "string",
    "string.escape",
    "string.special",
    "tag",
    "type",
    "type.builtin",
    "variable",
    "variable.builtin",
    "variable.parameter",
    "text.title",
    "text.literal",
    "text.uri",
    "text.reference",
    "text.emphasis",
    "text.strong",
    "markup.heading",
    "markup.raw",
    "markup.link",
    "markup.italic",
    "markup.bold",
];

/// A colored run on one line: chars `start..end`, index into `NAMES`.
pub type Span = (usize, usize, u8);

/// Files bigger than this aren't highlighted (each edit re-highlights the whole buffer, in the background).
const MAX_BYTES: usize = 2 << 20;

/// The language for a file: an installed one (see `languages`), else a built-in one.
pub fn lang_for(path: &Path) -> Option<&'static str> {
    if let Some(l) = crate::languages::for_path(path) {
        return Some(l);
    }
    let name = path.file_name()?.to_str()?;
    if matches!(name, "Cargo.lock" | "uv.lock" | "poetry.lock") {
        return Some("toml");
    }
    let ext = path.extension().and_then(|e| e.to_str())?;
    Some(match ext.to_ascii_lowercase().as_str() {
        "toml" => "toml",
        "json" | "jsonc" => "json",
        _ => return None,
    })
}

/// A language by the name injections (markdown code fences, HTML scripts, …) use for it.
fn canonical(name: &str) -> Option<&'static str> {
    if let Some(l) = crate::languages::by_name(name) {
        return Some(l);
    }
    Some(match name.to_ascii_lowercase().as_str() {
        "toml" => "toml",
        "json" => "json",
        _ => return None,
    })
}

/// The built-in grammars: small ones only; the rest are installed (`languages`).
fn builtin(name: &str) -> Option<(tree_sitter::Language, String, String)> {
    Some(match name {
        "toml" => (tree_sitter_toml_ng::LANGUAGE.into(), tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into(), String::new()),
        "json" => (tree_sitter_json::LANGUAGE.into(), tree_sitter_json::HIGHLIGHTS_QUERY.into(), String::new()),
        _ => return None,
    })
}

fn build(name: &'static str) -> Option<HighlightConfiguration> {
    let installed = crate::languages::installed().iter().any(|l| l.name == name);
    let (lang, hl, inj) =
        if installed { crate::languages::load(name).map_err(|e| eprintln!("pmux: {e}")).ok()? } else { builtin(name)? };
    let mut c = HighlightConfiguration::new(lang, name, &hl, &inj, "")
        .map_err(|e| eprintln!("pmux: {name} highlights: {e}"))
        .ok()?;
    c.configure(NAMES);
    Some(c)
}

/// The compiled configuration for a language (built once, kept for the process). A language that
/// had none is tried again once the installed languages change.
fn config(name: &str) -> Option<&'static HighlightConfiguration> {
    type Cache = HashMap<&'static str, (u64, Option<&'static HighlightConfiguration>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let name = canonical(name)?;
    let generation = crate::languages::generation();
    let mut m = CACHE.get_or_init(Default::default).lock().ok()?;
    match m.get(name) {
        Some((_, Some(c))) => return Some(c),
        Some((g, None)) if *g == generation => return None,
        _ => {}
    }
    let c = build(name).map(|c| &*Box::leak(Box::new(c)));
    m.insert(name, (generation, c));
    c
}

/// Run the highlighter; the explicit `'a` lets the 'static configs shorten to the source's lifetime.
fn run<'a>(
    hl: &'a mut Highlighter,
    cfg: &'a HighlightConfiguration,
    src: &'a str,
) -> Result<impl Iterator<Item = Result<HighlightEvent, tree_sitter_highlight::Error>> + 'a, tree_sitter_highlight::Error>
{
    hl.highlight(cfg, src.as_bytes(), None, None, |n| -> Option<&'a HighlightConfiguration> { config(n) })
}

/// Highlight `lines` (joined with '\n') as `lang`: one list of spans per line.
#[cfg(test)]
pub fn highlight(lang: &str, lines: &[String]) -> Vec<Vec<Span>> {
    highlight_src(lang, &lines.join("\n"))
}

/// Highlight `src` as `lang`: one list of spans per line. Takes ~0.3 ms per KB: run it off the
/// UI thread.
pub fn highlight_src(lang: &str, src: &str) -> Vec<Vec<Span>> {
    let mut out = vec![Vec::new(); src.split('\n').count()];
    let Some(cfg) = config(lang) else { return out };
    if src.len() > MAX_BYTES {
        return out;
    }
    let mut hl = Highlighter::new();
    let Ok(events) = run(&mut hl, cfg, src) else { return out };
    // Byte offset → (line, char column), walked forward as events arrive in order.
    let mut stack: Vec<u8> = Vec::new();
    let (mut line, mut col, mut at) = (0usize, 0usize, 0usize);
    for ev in events {
        let Ok(ev) = ev else { break };
        match ev {
            HighlightEvent::HighlightStart(h) => stack.push(h.0 as u8),
            HighlightEvent::HighlightEnd => {
                stack.pop();
            }
            HighlightEvent::Source { start, end } => {
                debug_assert!(start >= at);
                // Skip to `start` (no color), then color `start..end`, splitting at newlines.
                for (i, c) in src[at..end].char_indices() {
                    let colored = at + i >= start;
                    if c == '\n' {
                        line += 1;
                        col = 0;
                        continue;
                    }
                    if let (true, Some(&k)) = (colored, stack.last()) {
                        match out[line].last_mut() {
                            Some(s) if s.1 == col && s.2 == k => s.1 += 1,
                            _ => out[line].push((col, col + 1, k)),
                        }
                    }
                    col += 1;
                }
                at = end;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name_at(spans: &[Span], col: usize) -> Option<&'static str> {
        spans.iter().find(|s| s.0 <= col && col < s.1).map(|s| NAMES[s.2 as usize])
    }

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(std::string::ToString::to_string).collect()
    }

    #[test]
    fn builtin_languages_compile() {
        for l in ["toml", "json"] {
            assert!(config(l).is_some(), "{l}");
        }
    }

    #[test]
    fn toml_spans() {
        let h = highlight("toml", &lines(&["[pkg]", "name = \"hé\" # note", "n = 1"]));
        assert_eq!(name_at(&h[1], 0), Some("property"));
        assert_eq!(name_at(&h[1], 8), Some("string"), "char columns, not bytes");
        assert_eq!(name_at(&h[1], 14), Some("comment"));
        assert_eq!(name_at(&h[2], 4), Some("number"));
    }

    #[test]
    fn detects_languages() {
        assert_eq!(lang_for(Path::new("Cargo.lock")), Some("toml"));
        assert_eq!(lang_for(Path::new("a/b.JSON")), Some("json"));
        assert_eq!(lang_for(Path::new("x.unknown")), None);
    }

    /// Every language installed in `PMUX_TEST_LANGUAGES` loads and highlights:
    /// `PMUX_TEST_LANGUAGES=~/.pmux/languages cargo test -- --ignored`
    #[test]
    #[ignore = "needs installed languages"]
    fn installed_languages_highlight() {
        let Some(d) = std::env::var_os("PMUX_TEST_LANGUAGES") else { return };
        unsafe { std::env::set_var("PMUX_LANGUAGES_DIR", d) };
        let all = crate::languages::installed();
        assert!(!all.is_empty());
        for l in all.iter() {
            assert!(config(l.name).is_some(), "{}", l.name);
        }
        let has = |n: &str| all.iter().any(|l| l.name == n);
        if has("rust") {
            let h = highlight("rust", &lines(&["fn main() {", "    let s = \"hé\"; // note", "}"]));
            assert_eq!(name_at(&h[0], 0), Some("keyword"));
            assert_eq!(name_at(&h[1], 13), Some("string"));
            assert_eq!(name_at(&h[1], 19), Some("comment"));
        }
        if has("markdown") && has("rust") {
            let h = highlight("markdown", &lines(&["# Title", "", "```rust", "let x = 1;", "```"]));
            assert!(name_at(&h[0], 2).is_some());
            assert_eq!(name_at(&h[3], 0), Some("keyword"));
        }
    }
}
