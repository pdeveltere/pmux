//! Installable languages: tree-sitter grammars that live outside the binary, each in
//! `~/.pmux/languages/<name>/` as `language.toml`, the compiled grammar (`grammar.dylib` / `.so`),
//! `highlights.scm` and optionally `injections.scm`. pmux loads them with `dlopen` on first use.
//!
//! Three ways to get one there:
//! - `pmux language install <name>` (or the offer in an editor): a prebuilt pack from this repo's
//!   releases, listed in `assets/languages/registry.toml` and checked against the SHA-256 pinned in
//!   `assets/languages/hashes.toml` (a grammar is native code running inside pmux).
//! - `pmux language add <repo|dir>`: build any tree-sitter grammar from source with the system C
//!   compiler.
//! - Drop a folder in by hand.
//!
//! The folder is re-read whenever it changes (its modification time), so new languages work
//! without a restart.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

const REGISTRY: &str = include_str!("../assets/languages/registry.toml");
const HASHES: &str = include_str!("../assets/languages/hashes.toml");
const RELEASES: &str = "https://github.com/pdeveltere/pmux/releases/download";

/// The compiled grammar's file name in a language folder.
pub const LIB: &str = if cfg!(target_os = "macos") { "grammar.dylib" } else { "grammar.so" };

/// `assets/languages/registry.toml`.
#[derive(Deserialize)]
pub struct Registry {
    pub release: String,
    #[serde(rename = "language")]
    pub languages: Vec<Entry>,
}

/// A language in the registry (see `assets/languages/registry.toml` for the fields).
#[derive(Deserialize, Clone)]
pub struct Entry {
    pub name: String,
    pub title: String,
    pub repo: String,
    pub rev: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub symbol: Option<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub filenames: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub highlights: Vec<String>,
    #[serde(default)]
    pub injections: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
}

impl Entry {
    fn meta(&self) -> Meta {
        Meta {
            name: self.name.clone(),
            title: self.title.clone(),
            version: self.rev.clone(),
            source: format!("https://github.com/{}", self.repo),
            extensions: self.extensions.clone(),
            filenames: self.filenames.clone(),
            aliases: self.aliases.clone(),
            symbol: self.symbol.clone().unwrap_or_else(|| format!("tree_sitter_{}", self.name)),
        }
    }
}

/// `language.toml` in an installed language's folder.
#[derive(Deserialize, Serialize, Clone, Default)]
pub struct Meta {
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub filenames: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    /// The C function returning the grammar, `tree_sitter_<name>` by default.
    #[serde(default)]
    pub symbol: String,
}

/// An installed language.
pub struct Installed {
    pub name: &'static str,
    pub meta: Meta,
    pub dir: PathBuf,
}

/// The registry, parsed once (a test checks it parses).
pub fn registry() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(|| toml::from_str(REGISTRY).expect("assets/languages/registry.toml parses"))
}

/// This machine's pack platform, if packs are built for it.
pub fn platform() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("macos") // universal: arm64 + x86_64
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some("linux-aarch64")
    } else {
        None
    }
}

/// The pinned SHA-256 of `name`'s pack for `platform`.
fn pinned(platform: &str, name: &str) -> Option<String> {
    static H: OnceLock<toml::Table> = OnceLock::new();
    let t = H.get_or_init(|| toml::from_str(HASHES).expect("assets/languages/hashes.toml parses"));
    t.get(platform)?.get(name)?.as_str().map(str::to_string)
}

/// Where installed languages live.
pub fn dir() -> PathBuf {
    match std::env::var_os("PMUX_LANGUAGES_DIR") {
        Some(d) => PathBuf::from(d),
        None => crate::config::home().join(".pmux/languages"),
    }
}

/// `s` as a `&'static str`, leaked once per distinct name.
fn intern(s: &str) -> &'static str {
    static SET: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut set = SET.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&s) = set.get(s) {
        return s;
    }
    let s: &'static str = Box::leak(s.to_string().into_boxed_str());
    set.insert(s);
    s
}

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Bumped whenever the set of installed languages is re-read.
pub fn generation() -> u64 {
    installed();
    GENERATION.load(Ordering::Relaxed)
}

/// The installed languages, re-read when the folder's modification time changes.
pub fn installed() -> Arc<Vec<Installed>> {
    type Cache = Option<(Option<SystemTime>, Arc<Vec<Installed>>)>;
    static CACHE: Mutex<Cache> = Mutex::new(None);
    let d = dir();
    let mtime = std::fs::metadata(&d).and_then(|m| m.modified()).ok();
    let mut c = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((t, list)) = c.as_ref() {
        if *t == mtime {
            return list.clone();
        }
    }
    let list = Arc::new(scan(&d));
    GENERATION.fetch_add(1, Ordering::Relaxed);
    *c = Some((mtime, list.clone()));
    list
}

fn scan(d: &Path) -> Vec<Installed> {
    let Ok(rd) = std::fs::read_dir(d) else { return vec![] };
    let mut out: Vec<Installed> = rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let dir = e.path();
            let s = std::fs::read_to_string(dir.join("language.toml")).ok()?;
            let mut meta: Meta = toml::from_str(&s).map_err(|err| eprintln!("pmux: {}: {err}", dir.display())).ok()?;
            if meta.symbol.is_empty() {
                meta.symbol = format!("tree_sitter_{}", meta.name);
            }
            Some(Installed { name: intern(&meta.name), meta, dir })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(b.name));
    out
}

/// Whether a file matches by exact name or (case-insensitive) extension.
fn matches(path: &Path, extensions: &[String], filenames: &[String]) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    if filenames.iter().any(|f| f == name) {
        return true;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else { return false };
    extensions.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

/// The installed language for a file.
pub fn for_path(path: &Path) -> Option<&'static str> {
    installed().iter().find(|l| matches(path, &l.meta.extensions, &l.meta.filenames)).map(|l| l.name)
}

/// An installed language by name or alias (as injections and code fences name them).
pub fn by_name(name: &str) -> Option<&'static str> {
    let all = installed();
    let l = all.iter().find(|l| l.name.eq_ignore_ascii_case(name));
    let l = l.or_else(|| all.iter().find(|l| l.meta.aliases.iter().any(|a| a.eq_ignore_ascii_case(name))));
    l.map(|l| l.name)
}

/// The registry language a file would get, when it isn't installed and can be.
pub fn offer_for(path: &Path) -> Option<&'static Entry> {
    let plat = platform()?;
    let e = registry().languages.iter().find(|e| matches(path, &e.extensions, &e.filenames))?;
    let installed = installed().iter().any(|l| l.name == e.name);
    (!installed && pinned(plat, &e.name).is_some()).then_some(e)
}

/// Load a grammar from a compiled library, checking it's one this tree-sitter can use. The
/// library stays loaded for the rest of the process.
fn open_lib(lib: &Path, symbol: &str) -> Result<tree_sitter::Language, String> {
    use std::os::unix::ffi::OsStrExt;
    let mut p = lib.as_os_str().as_bytes().to_vec();
    p.push(0);
    let h = unsafe { libc::dlopen(p.as_ptr().cast(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if h.is_null() {
        let e = unsafe { std::ffi::CStr::from_ptr(libc::dlerror()) };
        return Err(format!("{}: {}", lib.display(), e.to_string_lossy()));
    }
    let sym = std::ffi::CString::new(symbol).map_err(|e| e.to_string())?;
    let f = unsafe { libc::dlsym(h, sym.as_ptr()) };
    if f.is_null() {
        return Err(format!("{}: no {symbol}", lib.display()));
    }
    // SAFETY: tree-sitter grammars export `const TSLanguage *tree_sitter_<name>(void)`.
    let f: unsafe extern "C" fn() -> *const () = unsafe { std::mem::transmute(f) };
    let lang = tree_sitter::Language::new(unsafe { tree_sitter_language::LanguageFn::from_raw(f) });
    let v = lang.abi_version();
    if !(tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION).contains(&v) {
        return Err(format!(
            "{}: grammar ABI {v}, pmux supports {}–{}",
            lib.display(),
            tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION,
            tree_sitter::LANGUAGE_VERSION
        ));
    }
    Ok(lang)
}

/// A language folder's grammar and queries: (language, highlights, injections).
fn open_dir(dir: &Path, symbol: &str) -> Result<(tree_sitter::Language, String, String), String> {
    let lang = open_lib(&dir.join(LIB), symbol)?;
    let hl = std::fs::read_to_string(dir.join("highlights.scm")).map_err(|e| format!("{}: {e}", dir.display()))?;
    let inj = std::fs::read_to_string(dir.join("injections.scm")).unwrap_or_default();
    Ok((lang, hl, inj))
}

/// An installed language's grammar and queries: (language, highlights, injections).
pub fn load(name: &str) -> Result<(tree_sitter::Language, String, String), String> {
    let all = installed();
    let l = all.iter().find(|l| l.name == name).ok_or_else(|| format!("{name} isn't installed"))?;
    open_dir(&l.dir, &l.meta.symbol)
}

/// Check a language folder loads and its queries compile.
fn check(dir: &Path, meta: &Meta) -> Result<(), String> {
    let (lang, hl, inj) = open_dir(dir, &meta.symbol)?;
    tree_sitter_highlight::HighlightConfiguration::new(lang, &meta.name, &hl, &inj, "")
        .map(drop)
        .map_err(|e| format!("{} queries: {e}", meta.name))
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let what = format!(
        "{} {}",
        cmd.get_program().to_string_lossy(),
        cmd.get_args().next().map(|a| a.to_string_lossy()).unwrap_or_default()
    );
    let out = cmd.output().map_err(|e| format!("{what}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = err.trim().lines().collect();
    Err(format!("{what} failed: {}", lines[lines.len().saturating_sub(8)..].join("\n")))
}

/// Download `url` to `dest` (HTTPS only; also local files when `PMUX_LANGUAGES_RELEASES` points
/// the packs elsewhere, for testing).
fn fetch(url: &str, dest: &Path) -> Result<(), String> {
    let proto = if std::env::var_os("PMUX_LANGUAGES_RELEASES").is_some() { "=https,file" } else { "=https" };
    run(Command::new("curl").args(["-fsSL", "--proto", proto, "--max-time", "300", "-o"]).arg(dest).arg(url))
        .map_err(|e| format!("download {url}: {e}"))
}

/// A fresh scratch folder inside the languages folder (same file system, so results can be
/// renamed into place). Dot-named, so `scan` skips it.
fn scratch(tag: &str) -> Result<PathBuf, String> {
    let d = dir().join(format!(".tmp-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    Ok(d)
}

/// Move a built or unpacked language folder into place as `name`, replacing any previous one.
fn place(src: &Path, name: &str) -> Result<(), String> {
    let dst = dir().join(name);
    let old = dir().join(format!(".old-{}-{name}", std::process::id()));
    if dst.exists() {
        std::fs::rename(&dst, &old).map_err(|e| format!("{}: {e}", dst.display()))?;
    }
    std::fs::rename(src, &dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

fn find_entry(name: &str) -> Option<&'static Entry> {
    let n = name.to_ascii_lowercase();
    registry().languages.iter().find(|e| e.name == n || e.title.eq_ignore_ascii_case(&n) || e.aliases.contains(&n))
}

/// Install registry languages (and what they need): the names installed, in order.
pub fn install(names: &[&str]) -> Result<Vec<String>, String> {
    let mut order: Vec<&'static Entry> = Vec::new();
    fn add(e: &'static Entry, top: bool, order: &mut Vec<&'static Entry>) -> Result<(), String> {
        if order.iter().any(|o| o.name == e.name) {
            return Ok(());
        }
        for r in &e.requires {
            let dep = find_entry(r).ok_or_else(|| format!("{}: requires unknown language {r}", e.name))?;
            add(dep, false, order)?;
        }
        if top || !installed().iter().any(|l| l.name == e.name) {
            order.push(e);
        }
        Ok(())
    }
    for n in names {
        let e = find_entry(n).ok_or_else(|| format!("no language {n} (see pmux language ls)"))?;
        add(e, true, &mut order)?;
    }
    for e in &order {
        install_one(e)?;
    }
    Ok(order.iter().map(|e| e.name.clone()).collect())
}

fn install_one(e: &Entry) -> Result<(), String> {
    let plat = platform().ok_or("no prebuilt languages for this platform: use pmux language add")?;
    let want =
        pinned(plat, &e.name).ok_or_else(|| format!("no {} build for {plat} yet: use pmux language add", e.title))?;
    let base =
        std::env::var("PMUX_LANGUAGES_RELEASES").unwrap_or_else(|_| format!("{RELEASES}/{}", registry().release));
    let url = format!("{base}/{}-{plat}.tar.gz", e.name);
    let tmp = scratch(&e.name)?;
    let res = (|| {
        let pack = tmp.join("pack.tar.gz");
        fetch(&url, &pack)?;
        let bytes = std::fs::read(&pack).map_err(|err| err.to_string())?;
        let got = crate::util::sha256_hex(&bytes);
        if got != want {
            return Err(format!("{}: checksum mismatch (got {got}, want {want}); not installed", e.name));
        }
        let x = tmp.join("x");
        std::fs::create_dir_all(&x).map_err(|err| err.to_string())?;
        run(Command::new("tar").arg("-xzf").arg(&pack).arg("-C").arg(&x))?;
        let unpacked = x.join(&e.name);
        if !unpacked.join("language.toml").is_file() {
            return Err(format!("{}: pack has no {}/language.toml", e.name, e.name));
        }
        place(&unpacked, &e.name)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

/// Remove an installed language.
pub fn remove(name: &str) -> Result<(), String> {
    let all = installed();
    let l = all.iter().find(|l| l.name == name).ok_or_else(|| format!("{name} isn't installed"))?;
    std::fs::remove_dir_all(&l.dir).map_err(|e| format!("{}: {e}", l.dir.display()))
}

/// Compile a grammar's `src` folder (parser.c, optional scanner.c / scanner.cc) into `out`.
/// macOS builds are universal (arm64 + x86_64).
fn compile(src: &Path, out: &Path) -> Result<(), String> {
    let arch: &[&str] = if cfg!(target_os = "macos") {
        &["-arch", "arm64", "-arch", "x86_64", "-mmacosx-version-min=11.0"]
    } else {
        &[]
    };
    let objs = out.with_extension("objs");
    std::fs::create_dir_all(&objs).map_err(|e| e.to_string())?;
    let mut cxx = false;
    let mut built = Vec::new();
    for f in ["parser.c", "scanner.c", "scanner.cc"] {
        let file = src.join(f);
        if !file.is_file() {
            if f == "parser.c" {
                return Err(format!("{}: no parser.c (a tree-sitter grammar's src folder?)", src.display()));
            }
            continue;
        }
        let is_cxx = f.ends_with(".cc");
        cxx |= is_cxx;
        let o = objs.join(format!("{f}.o"));
        let mut c = Command::new(if is_cxx { "c++" } else { "cc" });
        c.args(arch).args(["-c", "-O2", "-fPIC", "-w"]).arg(if is_cxx { "-std=c++14" } else { "-std=c11" });
        run(c.arg("-I").arg(src).arg(&file).arg("-o").arg(&o))?;
        built.push(o);
    }
    let mut l = Command::new(if cxx { "c++" } else { "cc" });
    l.args(arch);
    if cfg!(target_os = "macos") {
        l.args(["-dynamiclib", "-Wl,-x"]);
    } else {
        l.args(["-shared", "-s"]);
    }
    let r = run(l.args(&built).arg("-o").arg(out));
    let _ = std::fs::remove_dir_all(&objs);
    r
}

/// Build a language folder at `dest`: compiled grammar, queries, `language.toml`. Then check it
/// loads and its queries compile.
fn stage(meta: &Meta, src: &Path, highlights: &str, injections: &str, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    compile(src, &dest.join(LIB))?;
    let w = |f: &str, s: &str| std::fs::write(dest.join(f), s).map_err(|e| format!("{f}: {e}"));
    w("highlights.scm", highlights)?;
    if !injections.is_empty() {
        w("injections.scm", injections)?;
    }
    w("language.toml", &toml::to_string(meta).map_err(|e| e.to_string())?)?;
    check(dest, meta)
}

/// Download and unpack `repo` (GitHub `owner/name`) at tag `rev` into `work`, once per pair.
fn source(
    repo: &str,
    rev: &str,
    work: &Path,
    cache: &mut HashMap<(String, String), PathBuf>,
) -> Result<PathBuf, String> {
    let key = (repo.to_string(), rev.to_string());
    if let Some(p) = cache.get(&key) {
        return Ok(p.clone());
    }
    let slug = format!("{}-{rev}", repo.replace('/', "-"));
    let tgz = work.join(format!("{slug}.tar.gz"));
    fetch(&format!("https://codeload.github.com/{repo}/tar.gz/refs/tags/{rev}"), &tgz)?;
    let d = work.join(&slug);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    run(Command::new("tar").arg("-xzf").arg(&tgz).arg("-C").arg(&d).args(["--strip-components", "1"]))?;
    cache.insert(key, d.clone());
    Ok(d)
}

/// Concatenate query files: `path` in `root`, or `<language>:path` in that language's source.
fn queries(
    list: &[String],
    root: &Path,
    work: &Path,
    cache: &mut HashMap<(String, String), PathBuf>,
) -> Result<String, String> {
    let mut out = Vec::new();
    for q in list {
        let file = match q.split_once(':') {
            Some((other, p)) => {
                let e = find_entry(other).ok_or_else(|| format!("query {q}: no language {other}"))?;
                source(&e.repo, &e.rev, work, cache)?.join(p)
            }
            None => root.join(q),
        };
        out.push(std::fs::read_to_string(&file).map_err(|e| format!("query {q}: {}: {e}", file.display()))?);
    }
    Ok(out.join("\n"))
}

/// Build every registry language into `out/<name>-<platform>.tar.gz`, and write their hashes to
/// `out/hashes.toml` (copy it to `assets/languages/hashes.toml`). `only` limits it to some languages.
pub fn pack(out: &Path, only: &[&str]) -> Result<(), String> {
    let plat = platform().ok_or("no pack platform for this machine")?;
    let work = out.join(".src");
    let stage_dir = out.join(".stage");
    for d in [&work, &stage_dir] {
        let _ = std::fs::remove_dir_all(d);
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let mut cache = HashMap::new();
    let mut sums = BTreeMap::new();
    let mut failed = Vec::new();
    for e in &registry().languages {
        if !only.is_empty() && !only.contains(&e.name.as_str()) {
            continue;
        }
        let r = (|| {
            let root = source(&e.repo, &e.rev, &work, &mut cache)?;
            let hl = queries(&e.highlights, &root, &work, &mut cache)?;
            let inj = queries(&e.injections, &root, &work, &mut cache)?;
            let src = if e.path.is_empty() { root.join("src") } else { root.join(&e.path).join("src") };
            stage(&e.meta(), &src, &hl, &inj, &stage_dir.join(&e.name))?;
            let tgz = out.join(format!("{}-{plat}.tar.gz", e.name));
            run(Command::new("tar")
                .env("COPYFILE_DISABLE", "1")
                .arg("-czf")
                .arg(&tgz)
                .arg("-C")
                .arg(&stage_dir)
                .arg(&e.name))?;
            let bytes = std::fs::read(&tgz).map_err(|err| err.to_string())?;
            Ok::<_, String>((bytes.len(), crate::util::sha256_hex(&bytes)))
        })();
        match r {
            Ok((size, sum)) => {
                println!("{:<16} {:>7} KB  {sum}", e.name, size / 1024);
                sums.insert(e.name.clone(), sum);
            }
            Err(err) => {
                println!("{:<16} FAILED: {err}", e.name);
                failed.push(e.name.clone());
            }
        }
    }
    let mut toml = format!("# SHA-256 of each language pack of release {}, per platform.\n", registry().release);
    toml.push_str("# Written by `pmux language pack`; pmux installs only packs matching these.\n\n");
    toml.push_str(&format!("[{plat}]\n"));
    for (n, s) in &sums {
        toml.push_str(&format!("{n} = \"{s}\"\n"));
    }
    std::fs::write(out.join("hashes.toml"), toml).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&stage_dir);
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("failed: {}", failed.join(", ")))
    }
}

/// Where `language add` gets a grammar: a local folder, a GitHub `owner/name`, or a git URL.
fn checkout(spec: &str, rev: Option<&str>, work: &Path) -> Result<PathBuf, String> {
    let local = crate::config::expand(spec);
    if local.is_dir() {
        return Ok(local);
    }
    let url = if spec.contains("://") || spec.starts_with("git@") {
        spec.to_string()
    } else if spec.split('/').count() == 2 {
        format!("https://github.com/{spec}")
    } else {
        return Err(format!("{spec}: not a folder, owner/name or git URL"));
    };
    let d = work.join("repo");
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let git = |args: &[&str]| run(Command::new("git").arg("-C").arg(&d).args(args));
    git(&["init", "-q"])?;
    git(&["fetch", "-q", "--depth", "1", &url, rev.unwrap_or("HEAD")])?;
    git(&["checkout", "-q", "FETCH_HEAD"])?;
    Ok(d)
}

/// Options for `pmux language add`.
#[derive(Default)]
pub struct AddOpts<'a> {
    pub rev: Option<&'a str>,
    pub path: Option<&'a str>,
    pub name: Option<&'a str>,
    pub extensions: Option<Vec<String>>,
}

/// One grammar from a repo's `tree-sitter.json`.
#[derive(Deserialize, Default)]
struct TsGrammar {
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default, rename = "file-types")]
    file_types: Vec<String>,
    #[serde(default)]
    highlights: Option<StrOrList>,
    #[serde(default)]
    injections: Option<StrOrList>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StrOrList {
    One(String),
    Many(Vec<String>),
}

impl StrOrList {
    fn list(self) -> Vec<String> {
        match self {
            StrOrList::One(s) => vec![s],
            StrOrList::Many(v) => v,
        }
    }
}

/// Build a grammar from source and install it: the language's name.
pub fn add(spec: &str, o: &AddOpts) -> Result<String, String> {
    let work = scratch("add")?;
    let r = (|| {
        let root = checkout(spec, o.rev, &work)?;
        let sub = o.path.map_or_else(|| root.clone(), |p| root.join(p));
        let json: serde_json::Value = std::fs::read_to_string(root.join("tree-sitter.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let grammars: Vec<TsGrammar> =
            serde_json::from_value(json.get("grammars").cloned().unwrap_or_default()).unwrap_or_default();
        let want = o.path.map(|p| p.trim_matches('/'));
        let g = grammars
            .into_iter()
            .find(|g| want.is_none() || g.path.as_deref().map(|p| p.trim_start_matches("./").trim_matches('/')) == want)
            .unwrap_or_default();
        let fallback = {
            let base = crate::util::file_name(&sub);
            let base = if base == "repo" {
                spec.rsplit('/').next().unwrap_or(spec).trim_end_matches(".git").to_string()
            } else {
                base
            };
            base.trim_start_matches("tree-sitter-").replace('-', "_")
        };
        let name =
            o.name.map(str::to_string).or_else(|| (!g.name.is_empty()).then(|| g.name.clone())).unwrap_or(fallback);
        let find = |list: Option<StrOrList>, default: &str| -> Vec<PathBuf> {
            let list = list.map_or_else(|| vec![default.to_string()], StrOrList::list);
            list.iter().filter_map(|q| [root.join(q), sub.join(q)].into_iter().find(|p| p.is_file())).collect()
        };
        let read = |files: Vec<PathBuf>| -> String {
            files.iter().filter_map(|f| std::fs::read_to_string(f).ok()).collect::<Vec<_>>().join("\n")
        };
        let hl_files = find(g.highlights, "queries/highlights.scm");
        if hl_files.is_empty() {
            return Err(format!("{name}: no queries/highlights.scm in {}", sub.display()));
        }
        let hl = read(hl_files);
        let inj = read(find(g.injections, "queries/injections.scm"));
        let types = o.extensions.clone().unwrap_or(g.file_types);
        let (filenames, extensions): (Vec<String>, Vec<String>) =
            types.into_iter().partition(|t| t.starts_with('.') || t.starts_with(|c: char| c.is_ascii_uppercase()));
        let meta = Meta {
            name: name.clone(),
            title: name.clone(),
            version: o.rev.unwrap_or("HEAD").to_string(),
            source: spec.to_string(),
            extensions,
            filenames,
            aliases: vec![],
            symbol: format!("tree_sitter_{name}"),
        };
        let dest = work.join("out").join(&name);
        stage(&meta, &sub.join("src"), &hl, &inj, &dest)?;
        place(&dest, &name)?;
        Ok(name)
    })();
    let _ = std::fs::remove_dir_all(&work);
    r
}

const USAGE: &str = "usage:
  pmux language ls                         installed and installable languages
  pmux language install <name>...          install prebuilt languages
  pmux language rm <name>...               remove installed languages
  pmux language add <dir|owner/repo|git-url> [--rev <tag|commit>] [--path <subdir>]
                    [--name <name>] [--ext <ext,...>]
                                           build a tree-sitter grammar from source (needs a C compiler)
  pmux language pack <out-dir> [name...]   build the registry's packs (maintainers)";

/// `pmux language …`.
pub fn cli(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let fail = |e: String| {
        eprintln!("pmux: {e}");
        1
    };
    match a.as_slice() {
        ["ls" | "list"] => {
            let all = installed();
            println!("installed ({}):", dir().display());
            if all.is_empty() {
                println!("  (none)");
            }
            for l in all.iter() {
                println!("  {:<16} {:<12} {}", l.name, l.meta.version, l.meta.extensions.join(" "));
            }
            println!("available:");
            for e in &registry().languages {
                if !all.iter().any(|l| l.name == e.name) && e.extensions.len() + e.filenames.len() > 0 {
                    println!("  {:<16} {:<12} {}", e.name, e.rev, e.extensions.join(" "));
                }
            }
            0
        }
        ["install", names @ ..] if !names.is_empty() => match install(names) {
            Ok(done) => {
                println!("installed {}", done.join(", "));
                0
            }
            Err(e) => fail(e),
        },
        ["rm" | "remove", names @ ..] if !names.is_empty() => {
            for n in names {
                if let Err(e) = remove(n) {
                    return fail(e);
                }
                println!("removed {n}");
            }
            0
        }
        ["add", spec, rest @ ..] => {
            let mut o = AddOpts::default();
            let mut it = rest.iter();
            while let Some(&flag) = it.next() {
                let Some(&v) = it.next() else { return fail(format!("{flag} needs a value\n{USAGE}")) };
                match flag {
                    "--rev" => o.rev = Some(v),
                    "--path" => o.path = Some(v),
                    "--name" => o.name = Some(v),
                    "--ext" => {
                        o.extensions =
                            Some(v.split(',').map(|s| s.trim().trim_start_matches('.').to_string()).collect());
                    }
                    _ => return fail(format!("unknown option {flag}\n{USAGE}")),
                }
            }
            match add(spec, &o) {
                Ok(n) => {
                    println!("installed {n} in {}", dir().join(&n).display());
                    0
                }
                Err(e) => fail(e),
            }
        }
        ["pack", out, only @ ..] => match pack(Path::new(out), only) {
            Ok(()) => {
                println!("wrote {out}/hashes.toml");
                0
            }
            Err(e) => fail(e),
        },
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_consistent() {
        let r = registry();
        let mut names = HashSet::new();
        for e in &r.languages {
            assert!(names.insert(e.name.as_str()), "duplicate {}", e.name);
            assert!(!e.highlights.is_empty(), "{} has no highlights", e.name);
        }
        for e in &r.languages {
            for dep in &e.requires {
                assert!(names.contains(dep.as_str()), "{} requires unknown {dep}", e.name);
            }
            for q in e.highlights.iter().chain(&e.injections) {
                if let Some((l, _)) = q.split_once(':') {
                    assert!(names.contains(l), "{}: query from unknown {l}", e.name);
                }
            }
        }
        // Hashes only for registry languages.
        let t: toml::Table = toml::from_str(HASHES).unwrap();
        for (_, plat) in t {
            for (n, _) in plat.as_table().unwrap() {
                assert!(names.contains(n.as_str()), "hash for unknown {n}");
            }
        }
    }

    #[test]
    fn matches_names_and_extensions() {
        let ext = vec!["rs".to_string()];
        let names = vec!["Makefile".to_string(), ".zshrc".to_string()];
        assert!(matches(Path::new("a/b.RS"), &ext, &names));
        assert!(matches(Path::new("x/Makefile"), &ext, &names));
        assert!(matches(Path::new("/home/me/.zshrc"), &ext, &names));
        assert!(!matches(Path::new("b.rsx"), &ext, &names));
        assert!(!matches(Path::new("rs"), &ext, &names));
    }
}
