//! Fonts, shaping and glyph rasterization into the shared atlas.
//! Terminal cells take a fast path: (char, style) → cached glyph, no per-frame shaping.
//! UI text (sidebar, headers) is shaped with cosmic-text and cached per string.
use crate::gpu::{ATLAS, ATLAS_MAX};
use crate::icons::{self, Icon};
use cosmic_text::fontdb;
use cosmic_text::{
    Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent, Weight,
};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy)]
pub struct Glyph {
    pub uv: [f32; 4],
    pub left: i32,
    pub top: i32,
    pub color: bool,
}

/// RGBA pixels waiting to be copied into the atlas at (x, y) by the renderer.
pub struct Upload {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// A shaped UI string: glyphs at integer offsets from the line's top-left.
pub struct Shaped {
    pub glyphs: Vec<(CacheKey, i32, i32, f32)>, // key, x, y (baseline-relative), advance end
    pub width: f32,
    pub ascent: f32,
}

/// A terminal cell's glyph: cache key and its offset within the cell.
type CellGlyph = (CacheKey, i32, i32);

/// Font state and every glyph cache. All caches and the atlas are dropped together on `reset`
/// (zoom, scale change) or when the atlas overflows.
pub struct Fonts {
    fs: FontSystem,
    swash: SwashCache,
    mono: String,
    ui: String,
    /// The system's defaults, for empty settings and families that aren't installed.
    default_mono: String,
    default_ui: String,
    /// The settings last applied: (terminal family, UI family, size); `configure` compares.
    applied: (String, String, f32),
    /// Whether the terminal and UI families have (bold, italic) faces.
    styles: ((bool, bool), (bool, bool)),
    pub scale: f32,
    /// UI text and icons are drawn this much bigger (`App::font_choice`). Shaped text and icons
    /// are cached by pixel size, so changing it needs no reset.
    pub ui_zoom: f32,
    pub mono_pt: f32,
    pub cell_w: f32,
    pub cell_h: f32,
    pub baseline: f32,
    /// (char, style) → glyph key and offset; `None` when no font has it.
    cells: HashMap<(char, u8), Option<CellGlyph>>,
    /// Fast path for ASCII cells, indexed `style * 128 + char`: the finished glyph, so drawing a
    /// terminal of plain text does no hashing. Outer `None` = not looked up yet.
    ascii: Vec<Option<Option<(Glyph, i32, i32)>>>,
    glyphs: HashMap<CacheKey, Option<Glyph>>,
    /// Shaped UI strings by (px, bold, mono), then text: looked up by `&str`, so a cache hit
    /// doesn't allocate. `shaped_n` counts the strings, to bound the cache.
    shaped: HashMap<(u32, bool, bool), HashMap<String, Rc<Shaped>>>,
    shaped_n: usize,
    icons: HashMap<(usize, u32), Option<Glyph>>,
    /// Atlas side in texels (the renderer matches its texture to it).
    pub atlas: u32,
    // Shelf packer state.
    sx: u32,
    sy: u32,
    sh: u32,
    pub uploads: Vec<Upload>,
    /// Atlas filled up this frame: caches were dropped, redraw once more.
    pub overflowed: bool,
}

/// Whether the font's 'i', 'M' and 'W' have the same advance (a fixed-width font).
fn fixed_width(data: &[u8], index: u32) -> bool {
    let Some(f) = swash::FontRef::from_index(data, index as usize) else { return false };
    let (cmap, m) = (f.charmap(), f.glyph_metrics(&[]));
    let w = |c| Some(cmap.map(c)).filter(|g| *g != 0).map(|g| m.advance_width(g));
    match (w('i'), w('M'), w('W')) {
        (Some(a), Some(b), Some(c)) => a > 0.0 && a == b && b == c,
        _ => false,
    }
}

/// Give faces named bold that say they're regular their real weight. Older fonts (Courier's
/// `.ttc` among them) report every face as 400, so asking for bold found no face and fell back
/// to another family.
fn fix_bold_weights(db: &mut fontdb::Database) {
    let named = |ps: &str| {
        let style = ps.rsplit_once('-').map_or("", |(_, s)| s).to_ascii_lowercase();
        if style.contains("semibold") || style.contains("demibold") {
            Some(fontdb::Weight::SEMIBOLD)
        } else if style.contains("bold") {
            Some(fontdb::Weight::BOLD)
        } else {
            None
        }
    };
    let wrong: Vec<_> =
        db.faces().filter_map(|f| Some((f.id, named(&f.post_script_name).filter(|w| f.weight < *w)?))).collect();
    for (id, w) in wrong {
        let Some(mut info) = db.face(id).cloned() else { continue };
        db.remove_face(id);
        info.weight = w;
        db.push_face_info(info);
    }
}

/// Whether family `fam` has a bold face, and an italic one (without, bold or italic text uses
/// its regular face rather than some other family's).
fn has_styles(fs: &FontSystem, fam: &str) -> (bool, bool) {
    if matches!(fam, "monospace" | "sans-serif") {
        return (true, true);
    }
    let faces = || fs.db().faces().filter(|f| f.families.iter().any(|(n, _)| n == fam));
    (faces().any(|f| f.weight >= fontdb::Weight::SEMIBOLD), faces().any(|f| f.style != fontdb::Style::Normal))
}

/// The family macOS would draw `c` with when the font at `path` (face `index`) lacks it:
/// CoreText's cascade list, as Terminal.app uses. cosmic-text's own short fallback list picks
/// e.g. the color emoji for ⏺. Opened by file, since CoreText won't open hidden system families
/// (`.SF NS Mono`) by name.
#[cfg(target_os = "macos")]
fn system_fallback(path: &std::path::Path, index: u32, c: char) -> Option<String> {
    use objc2_foundation::{NSString, NSURL};
    use std::ffi::c_void;
    #[repr(C)]
    struct CFRange {
        loc: isize,
        len: isize,
    }
    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        fn CTFontManagerCreateFontDescriptorsFromURL(url: &NSURL) -> *const c_void;
        fn CTFontCreateWithFontDescriptor(d: *const c_void, size: f64, matrix: *const c_void) -> *const c_void;
        fn CTFontCreateForString(font: *const c_void, s: &NSString, r: CFRange) -> *const c_void;
        fn CTFontCopyFamilyName(font: *const c_void) -> *mut NSString;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayGetCount(a: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(a: *const c_void, i: isize) -> *const c_void;
        fn CFRelease(o: *const c_void);
    }
    let url = unsafe { NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy())) };
    let text = NSString::from_str(c.encode_utf8(&mut [0u8; 4]));
    unsafe {
        let descs = CTFontManagerCreateFontDescriptorsFromURL(&url);
        if descs.is_null() {
            return None;
        }
        let n = CFArrayGetCount(descs);
        let font = if n > 0 {
            let d = CFArrayGetValueAtIndex(descs, (index as isize).min(n - 1));
            CTFontCreateWithFontDescriptor(d, 13.0, std::ptr::null())
        } else {
            std::ptr::null()
        };
        CFRelease(descs);
        if font.is_null() {
            return None;
        }
        let fb = CTFontCreateForString(font, &text, CFRange { loc: 0, len: text.length() as isize });
        CFRelease(font);
        if fb.is_null() {
            return None;
        }
        let fam = CTFontCopyFamilyName(fb);
        CFRelease(fb);
        let out = fam.as_ref().map(ToString::to_string);
        if !fam.is_null() {
            CFRelease(fam.cast());
        }
        out
    }
}

#[cfg(not(target_os = "macos"))]
fn system_fallback(_path: &std::path::Path, _index: u32, _c: char) -> Option<String> {
    None
}

fn pick(fs: &FontSystem, names: &[&str]) -> Option<String> {
    let db = fs.db();
    names
        .iter()
        .find(|n| db.faces().any(|f| f.families.iter().any(|(fam, _)| fam == *n)))
        .map(std::string::ToString::to_string)
}

/// Zed's default `buffer_font_size` (terminal inherits it).
pub const MONO_PT: f32 = 15.0;
/// Zed's `ui_font_size` is 16 and its default label is 0.875rem = 14px; our base label is 13pt.
const UI_SCALE: f32 = 16.0 * 0.875 / 13.0;

impl Fonts {
    pub fn new(scale: f32) -> Self {
        let (locale, mut db) = FontSystem::new().into_locale_and_db();
        fix_bold_weights(&mut db);
        let fs = FontSystem::new_with_locale_and_db(locale, db);
        let mono = pick(&fs, &[".SF NS Mono", "SF Mono", "Menlo", "DejaVu Sans Mono", "Consolas", "Liberation Mono"])
            .unwrap_or_else(|| "monospace".into());
        let ui = pick(
            &fs,
            &[
                "System Font",
                "SF Pro Text",
                "SF Pro",
                "Helvetica Neue",
                "Segoe UI",
                "Cantarell",
                "Noto Sans",
                "DejaVu Sans",
            ],
        )
        .unwrap_or_else(|| "sans-serif".into());
        let styles = (has_styles(&fs, &mono), has_styles(&fs, &ui));
        let mut f = Fonts {
            fs,
            swash: SwashCache::new(),
            default_mono: mono.clone(),
            default_ui: ui.clone(),
            applied: (String::new(), String::new(), MONO_PT),
            styles,
            mono,
            ui,
            scale,
            ui_zoom: 1.0,
            mono_pt: MONO_PT,
            cell_w: 8.0,
            cell_h: 16.0,
            baseline: 12.0,
            cells: HashMap::new(),
            ascii: vec![None; 4 * 128],
            glyphs: HashMap::new(),
            shaped: HashMap::new(),
            shaped_n: 0,
            icons: HashMap::new(),
            atlas: ATLAS,
            sx: 0,
            sy: 0,
            sh: 0,
            uploads: vec![],
            overflowed: false,
        };
        f.reset();
        f
    }

    fn attrs(fam: &str, bold: bool, italic: bool) -> Attrs<'_> {
        let fam = match fam {
            "monospace" => Family::Monospace,
            "sans-serif" => Family::SansSerif,
            n => Family::Name(n),
        };
        Attrs::new().family(fam).weight(if bold { Weight::BOLD } else { Weight::NORMAL }).style(if italic {
            Style::Italic
        } else {
            Style::Normal
        })
    }

    /// Use these settings (empty family = the default), when they changed since last time:
    /// the size resets any ⌘=/⌘- zoom. Returns families that aren't installed.
    pub fn configure(&mut self, mono: &str, ui: &str, size: f32) -> Vec<String> {
        if (self.applied.0.as_str(), self.applied.1.as_str(), self.applied.2) == (mono, ui, size) {
            return vec![];
        }
        self.applied = (mono.to_string(), ui.to_string(), size);
        let mut missing = vec![];
        let mut resolve = |want: &str, default: &str| {
            if want.is_empty() {
                default.to_string()
            } else if let Some(f) = pick(&self.fs, &[want]) {
                f
            } else {
                missing.push(want.to_string());
                default.to_string()
            }
        };
        self.mono = resolve(mono, &self.default_mono.clone());
        self.ui = resolve(ui, &self.default_ui.clone());
        self.styles = (has_styles(&self.fs, &self.mono), has_styles(&self.fs, &self.ui));
        self.mono_pt = size;
        self.reset();
        missing
    }

    /// The terminal size the settings ask for (⌘0 goes back to it).
    pub fn base_pt(&self) -> f32 {
        self.applied.2
    }

    /// Installed font families: (monospaced, all), sorted, without hidden system ones.
    /// A family is monospaced when its regular face says so, or (since many fixed-width fonts,
    /// Monaco and Courier among them, don't set the flag) when 'i', 'M' and 'W' are as wide.
    pub fn families(&self) -> (Vec<String>, Vec<String>) {
        let db = self.fs.db();
        let mut seen: HashMap<&str, bool> = HashMap::new();
        for f in db.faces() {
            let Some((name, _)) = f.families.first() else { continue };
            if name.starts_with('.') || seen.get(name.as_str()) == Some(&true) {
                continue;
            }
            let mono = f.monospaced
                || (f.weight == fontdb::Weight::NORMAL
                    && f.style == fontdb::Style::Normal
                    && db.with_face_data(f.id, fixed_width).unwrap_or(false));
            *seen.entry(name.as_str()).or_default() |= mono;
        }
        let mut all: Vec<String> = seen.keys().map(|n| (*n).to_string()).collect();
        all.sort_unstable_by_key(|n| n.to_lowercase());
        let mono = all.iter().filter(|n| seen[n.as_str()]).cloned().collect();
        (mono, all)
    }

    /// Recompute cell metrics and drop every cache (scale or font size changed).
    pub fn reset(&mut self) {
        self.cells.clear();
        self.ascii.fill(None);
        self.glyphs.clear();
        self.shaped.clear();
        self.shaped_n = 0;
        self.icons.clear();
        self.swash = SwashCache::new();
        self.sx = 0;
        self.sy = 0;
        self.sh = 0;
        self.uploads.clear();
        let px = (self.mono_pt * self.scale).round();
        let line = (px * 1.3).round();
        let fam = self.mono.clone();
        let attrs = Self::attrs(&fam, false, false);
        let mut b = Buffer::new(&mut self.fs, Metrics::new(px, line));
        b.set_text("M", &attrs, Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fs, false);
        if let Some(run) = b.layout_runs().next() {
            self.baseline = run.line_y.round();
            self.cell_w = run.glyphs.first().map(|g| g.w).unwrap_or(px * 0.6).round().max(1.0);
        }
        self.cell_h = line;
    }

    fn shape(&mut self, s: &str, px: f32, mono: bool, bold: bool, italic: bool) -> Shaped {
        let fam = if mono { self.mono.clone() } else { self.ui.clone() };
        let has = if mono { self.styles.0 } else { self.styles.1 };
        self.shape_in(&fam, has, s, px, bold, italic)
    }

    fn shape_in(&mut self, fam: &str, has: (bool, bool), s: &str, px: f32, bold: bool, italic: bool) -> Shaped {
        // Without the face asked for, the family's regular one beats another family's.
        let attrs = Self::attrs(fam, bold && has.0, italic && has.1);
        let mut b = Buffer::new(&mut self.fs, Metrics::new(px, (px * 1.3).round()));
        b.set_size(None, None);
        b.set_text(s, &attrs, Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fs, false);
        let mut out = Shaped { glyphs: vec![], width: 0.0, ascent: 0.0 };
        if let Some(run) = b.layout_runs().next() {
            out.ascent = run.line_y;
            out.width = run.line_w;
            for g in run.glyphs {
                let p = g.physical((0.0, 0.0), 1.0);
                out.glyphs.push((p.cache_key, p.x, p.y, g.x + g.w));
            }
        }
        out
    }

    /// Glyph for one terminal cell. `style`: bit 0 bold, bit 1 italic.
    pub fn cell(&mut self, c: char, style: u8) -> Option<(Glyph, i32, i32)> {
        let slot = (c.is_ascii() && style < 4).then(|| style as usize * 128 + c as usize);
        if let Some(hit) = slot.and_then(|i| self.ascii[i]) {
            return hit;
        }
        let g = self.cell_slow(c, style);
        if let (Some(i), false) = (slot, self.overflowed) {
            self.ascii[i] = Some(g);
        }
        g
    }

    fn cell_slow(&mut self, c: char, style: u8) -> Option<(Glyph, i32, i32)> {
        let k = match self.cells.get(&(c, style)) {
            Some(k) => *k,
            None => {
                let px = (self.mono_pt * self.scale).round();
                let mut buf = [0u8; 4];
                let (bold, italic) = (style & 1 != 0, style & 2 != 0);
                let s = c.encode_utf8(&mut buf);
                let fallback = if c.is_ascii() { None } else { self.fallback_family(c) };
                let sh = match fallback {
                    Some((fam, has)) => self.shape_in(&fam, has, s, px, bold, italic),
                    None => self.shape(s, px, true, bold, italic),
                };
                let k = sh.glyphs.first().map(|g| (g.0, g.1, g.2));
                self.cells.insert((c, style), k);
                k
            }
        }?;
        Some((self.glyph(k.0)?, k.1, k.2))
    }

    /// The installed family the system would use for `c`, when it isn't the terminal font.
    fn fallback_family(&mut self, c: char) -> Option<(String, (bool, bool))> {
        let attrs = Self::attrs(&self.mono, false, false);
        let id = self.fs.db().query(&fontdb::Query { families: &[attrs.family], ..Default::default() })?;
        let face = self.fs.db().face(id)?;
        let (fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _)) = &face.source else { return None };
        let fam = system_fallback(path, face.index, c)?;
        if face.families.iter().any(|(n, _)| *n == fam) {
            return None;
        }
        let fam = pick(&self.fs, &[fam.as_str()])?;
        let has = has_styles(&self.fs, &fam);
        Some((fam, has))
    }

    pub fn ui(&mut self, s: &str, pt: f32, bold: bool, mono: bool) -> Rc<Shaped> {
        let px = (pt * UI_SCALE * self.scale * self.ui_zoom).round();
        let key = (px.to_bits(), bold, mono);
        if let Some(r) = self.shaped.get(&key).and_then(|m| m.get(s)) {
            return r.clone();
        }
        if self.shaped_n > 4000 {
            self.shaped.clear();
            self.shaped_n = 0;
        }
        let r = Rc::new(self.shape(s, px, mono, bold, false));
        self.shaped.entry(key).or_default().insert(s.to_string(), r.clone());
        self.shaped_n += 1;
        r
    }

    pub fn line_h(&self, pt: f32) -> f32 {
        ((pt * UI_SCALE * self.scale * self.ui_zoom).round() * 1.3).round()
    }

    /// Rasterize (once) and place in the atlas.
    pub fn glyph(&mut self, key: CacheKey) -> Option<Glyph> {
        if let Some(g) = self.glyphs.get(&key) {
            return *g;
        }
        let img = self.swash.get_image_uncached(&mut self.fs, key);
        let g = img.and_then(|img| {
            let color = matches!(img.content, SwashContent::Color);
            let rgba = match img.content {
                SwashContent::Mask => img.data.iter().flat_map(|a| [255, 255, 255, *a]).collect(),
                SwashContent::SubpixelMask => img.data.chunks(4).flat_map(|p| [255, 255, 255, p[1]]).collect(),
                SwashContent::Color => img.data,
            };
            self.place(img.placement.width, img.placement.height, rgba, img.placement.left, img.placement.top, color)
        });
        if !self.overflowed {
            self.glyphs.insert(key, g);
        }
        g
    }

    /// Reserve atlas space and queue the upload.
    fn place(&mut self, w: u32, h: u32, rgba: Vec<u8>, left: i32, top: i32, color: bool) -> Option<Glyph> {
        if w == 0 || h == 0 {
            return None;
        }
        if self.sx + w + 1 > self.atlas {
            self.sx = 0;
            self.sy += self.sh + 1;
            self.sh = 0;
        }
        if self.sy + h + 1 > self.atlas || w + 1 > self.atlas {
            self.overflowed = true;
            return None;
        }
        let (x, y) = (self.sx, self.sy);
        self.sx += w + 1;
        self.sh = self.sh.max(h);
        self.uploads.push(Upload { x, y, w, h, rgba });
        Some(Glyph { uv: [x as f32, y as f32, w as f32, h as f32], left, top, color })
    }

    /// An icon rendered at `pt` points into a square mask. Drawn from its top-left corner.
    pub fn icon(&mut self, icon: &'static Icon, pt: f32) -> Option<Glyph> {
        let px = (pt * self.scale * self.ui_zoom).round() as u32;
        let key = (std::ptr::from_ref::<Icon>(icon) as usize, px);
        if let Some(g) = self.icons.get(&key) {
            return *g;
        }
        let mask = icons::rasterize(icon, px);
        let g = self.place(px, px, mask.iter().flat_map(|a| [255, 255, 255, *a]).collect(), 0, 0, false);
        if !self.overflowed {
            self.icons.insert(key, g);
        }
        g
    }

    /// Called after a frame if the atlas overflowed: start over with an empty, bigger atlas.
    pub fn take_overflow(&mut self) -> bool {
        if self.overflowed {
            self.overflowed = false;
            self.atlas = (self.atlas * 2).min(ATLAS_MAX);
            let (w, c, b) = (self.cell_w, self.cell_h, self.baseline);
            self.reset();
            (self.cell_w, self.cell_h, self.baseline) = (w, c, b);
            return true;
        }
        false
    }
}
