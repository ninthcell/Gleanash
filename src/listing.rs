//! What the grid shows: the views (all, a folder, a tag, the trash …), the
//! search and the filters, the sort order, and the counts beside them. One
//! implementation for the command dispatcher's paged list (`control.rs`). Everything here is O(items) and meant to run once per
//! change of the library or of the query, never per frame.

use crate::i18n::tr;
use gleanash_shared::{Item, Library};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(tag = "view", content = "arg", rename_all = "snake_case")]
pub enum View {
    #[default]
    All,
    Uncat,
    Untagged,
    Recent,
    /// Shuffled with this seed.
    Random(u64),
    Tags,
    Trash,
    Folder(String),
    Tag(String),
    /// On a cache: what is only on this device. [`select`] shows all here; the dispatcher knows which (`Model::list`).
    #[serde(rename = "onlyhere")]
    OnlyHere,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum SortBy {
    #[default]
    Added,
    Name,
    Size,
    Star,
    Modified,
    Pixels,
    /// Date taken from the file's metadata (`taken`); items without one go last either way.
    Taken,
}

impl SortBy {
    pub const ALL: [SortBy; 7] = [SortBy::Added, SortBy::Name, SortBy::Size, SortBy::Star, SortBy::Modified, SortBy::Pixels, SortBy::Taken];
    pub fn label(self) -> &'static str {
        match self {
            SortBy::Added => tr("추가한 날짜"),
            SortBy::Name => tr("이름"),
            SortBy::Size => tr("파일 크기"),
            SortBy::Star => tr("별점"),
            SortBy::Modified => tr("수정한 날짜"),
            SortBy::Pixels => tr("해상도"),
            SortBy::Taken => tr("찍은 날짜"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeFilter {
    Landscape,
    Portrait,
    Square,
    Panorama,
}

impl ShapeFilter {
    pub const ALL: [ShapeFilter; 4] = [ShapeFilter::Landscape, ShapeFilter::Portrait, ShapeFilter::Square, ShapeFilter::Panorama];
    pub fn label(self) -> &'static str {
        match self {
            ShapeFilter::Landscape => tr("가로"),
            ShapeFilter::Portrait => tr("세로"),
            ShapeFilter::Square => tr("정사각형"),
            ShapeFilter::Panorama => tr("파노라마"),
        }
    }
    pub fn matches(self, it: &Item) -> bool {
        if it.width == 0 || it.height == 0 {
            return false;
        }
        let r = it.width as f32 / it.height as f32;
        match self {
            ShapeFilter::Landscape => r > 1.05,
            ShapeFilter::Portrait => r < 0.95,
            ShapeFilter::Square => (0.95..=1.05).contains(&r),
            ShapeFilter::Panorama => r >= 2.0,
        }
    }
}

/// What kind of entry (`filters.kind` in the command surface; absent = every kind).
/// Kept in the v1 surface though the web UI no longer shows the segmented filter.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KindFilter {
    /// Every file that is not a video or an audio file, not an address-only entry and not a board.
    Image,
    /// `mime` video/*.
    Video,
    /// `mime` audio/* (mp3, wav, ogg, …).
    Audio,
    /// An address-only entry (no file yet), or an `url` file.
    Link,
    /// A mood board.
    Board,
}

impl KindFilter {
    pub fn matches(self, it: &Item) -> bool {
        let link = it.ext == "url" || (it.fk.is_empty() && !it.url.is_empty());
        let video = it.mime.starts_with("video/");
        let audio = it.mime.starts_with("audio/");
        let board = it.board.is_some();
        match self {
            KindFilter::Image => !link && !video && !audio && !board,
            KindFilter::Video => video,
            KindFilter::Audio => audio,
            KindFilter::Link => link,
            KindFilter::Board => board,
        }
    }
}

/// The colour filter (`filters.color`): a chosen colour and a half-width per
/// axis, all in OKLCH terms (`ok_hsv`): `h` the hue in degrees (0 up to 360), `s` = chroma / cusp chroma and
/// `v` = OKLab L in percent (kept fine enough that the picked colour comes back as it was, `stored_hsv`); `dh`
/// 0..=180, `ds` and `dv` 0..=100. An axis at its maximum is not judged.
/// An item passes when the palette colours inside the ranges weigh at least `COVERAGE_MIN` percent.
/// The old `{rgb, acc}` value is still read (`ColorWire`). The web's `colorMatches` (`web/js/1-core.js`)
/// applies the same rule; both are pinned by the same fixed vectors (`color_vectors` below,
/// `web/tests/tauri_adapter.mjs`).
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(from = "ColorWire")]
pub struct ColorFilter {
    pub h: f64,
    pub s: f64,
    pub v: f64,
    pub dh: u8,
    pub ds: u8,
    pub dv: u8,
}

/// The default half-widths (hue in degrees, saturation and value in percent).
const COLOR_DH: u8 = 30;
const COLOR_DS: u8 = 35;
const COLOR_DV: u8 = 35;
/// A colour with less OKLab chroma than this has no hue for the filter (grey, white, black).
const GREY_CHROMA: f64 = 0.02;
/// The share of the picture (percent) that must be inside the ranges.
const COVERAGE_MIN: u32 = 20;
/// The weights of a palette without recorded shares, by rank (the palette is stored most-used first).
const RANK_WEIGHTS: [u8; 6] = [40, 22, 15, 10, 8, 5];

/// What may arrive: the value above (ranges left out are the defaults; numbers are brought into range),
/// or the old `{rgb, acc}`, which becomes that colour with the default ranges (`acc` is dropped).
#[derive(Deserialize)]
#[serde(untagged)]
enum ColorWire {
    Ranges { h: f64, s: f64, v: f64, dh: Option<u32>, ds: Option<u32>, dv: Option<u32> },
    Rgb { rgb: [u8; 3] },
}

impl From<ColorWire> for ColorFilter {
    fn from(w: ColorWire) -> ColorFilter {
        let pct = |x: u32| x.min(100) as u8;
        match w {
            ColorWire::Ranges { h, s, v, dh, ds, dv } => {
                let (h, s, v) = stored_hsv(h, s, v);
                ColorFilter { h, s, v, dh: dh.map_or(COLOR_DH, |x| x.min(180) as u8), ds: ds.map_or(COLOR_DS, pct), dv: dv.map_or(COLOR_DV, pct) }
            }
            ColorWire::Rgb { rgb } => ColorFilter::from_rgb(rgb),
        }
    }
}

/// (h, s, v) as the filter keeps them (`cleanColor` in the web does the same): the hue round the circle to
/// 0.000001 degrees (the cusp table is steep just below pure blue), s and v within 0..=100 to 0.001.
fn stored_hsv(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let round = |x: f64, k: f64| (x * k).round() / k;
    (round(h.rem_euclid(360.0), 1e6) % 360.0, round(s.clamp(0.0, 100.0), 1e3), round(v.clamp(0.0, 100.0), 1e3))
}

/// An sRGB channel (0..=1) to linear light.
fn srgb_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear sRGB to OKLab (Björn Ottosson's matrices): [L, a, b].
fn linear_to_oklab([r, g, b]: [f64; 3]) -> [f64; 3] {
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s, 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s]
}

/// Linear sRGB to OKLCH: (L, chroma, hue in degrees 0..360).
fn linear_to_oklch(rgb: [f64; 3]) -> (f64, f64, f64) {
    let [l, a, b] = linear_to_oklab(rgb);
    (l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
}

/// The cusp of an OKLCH hue: (L, chroma) of the most colourful sRGB colour of that hue. Every cusp is a
/// pure HSV colour (s = v = 1), so the table is the HSV ring walked in 0.1° steps, sorted by OKLCH hue,
/// and interpolated (`okCusp` in the web builds it the same way). Next to
/// pure blue the OKLCH hue turns back for a few degrees of the ring: those less colourful points are left
/// out (walking the ring downwards, a point is kept only if its hue is below the last one kept).
pub fn ok_cusp(h: f64) -> (f64, f64) {
    static TABLE: std::sync::OnceLock<Vec<(f64, f64, f64)>> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let ring: Vec<(f64, f64, f64)> = (0..3600)
            .map(|k| {
                let x = (k as f64 / 10.0) / 60.0;
                let (i, f) = (x.floor(), x - x.floor());
                let rgb = [[1.0, f, 0.0], [1.0 - f, 1.0, 0.0], [0.0, 1.0, f], [0.0, 1.0 - f, 1.0], [f, 0.0, 1.0], [1.0, 0.0, 1.0 - f]][i as usize];
                let (l, c, h) = linear_to_oklch(rgb.map(srgb_linear));
                (h, l, c)
            })
            .collect();
        let (red, mut last) = (ring[0].0, 360.0);
        let mut t: Vec<(f64, f64, f64)> = ring
            .into_iter()
            .rev()
            .filter(|e| {
                let from_red = (e.0 - red).rem_euclid(360.0);
                let keep = from_red < last;
                if keep {
                    last = from_red;
                }
                keep
            })
            .collect();
        t.sort_by(|a, b| a.0.total_cmp(&b.0));
        t
    });
    let h = h.rem_euclid(360.0);
    let i = t.partition_point(|e| e.0 <= h);
    let (lo, hi) = (t[(i + t.len() - 1) % t.len()], t[i % t.len()]);
    let span = (hi.0 - lo.0).rem_euclid(360.0);
    let f = if span > 0.0 { (h - lo.0).rem_euclid(360.0) / span } else { 0.0 };
    (lo.1 + (hi.1 - lo.1) * f, lo.2 + (hi.2 - lo.2) * f)
}

/// A colour as the filter sees it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct OkHsv {
    /// OKLCH hue in degrees, 0..360 (noise for a grey: look at `c`).
    pub h: f64,
    /// Saturation: chroma / the chroma of the hue's cusp, 0..=1.
    pub s: f64,
    /// Value: OKLab L, 0..=1.
    pub v: f64,
    /// OKLab chroma.
    pub c: f64,
}

pub fn ok_hsv(rgb: [u8; 3]) -> OkHsv {
    let (l, c, h) = linear_to_oklch(rgb.map(|x| srgb_linear(x as f64 / 255.0)));
    OkHsv { h, s: (c / ok_cusp(h).1).min(1.0), v: l.clamp(0.0, 1.0), c }
}

/// The distance of two hues round the circle, 0..=180.
fn hue_distance(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

impl ColorFilter {
    /// The colour `rgb` with the default ranges (a grey has no hue: 0).
    pub fn from_rgb(rgb: [u8; 3]) -> ColorFilter {
        let x = ok_hsv(rgb);
        let grey = rgb[0] == rgb[1] && rgb[1] == rgb[2];
        let (h, s, v) = stored_hsv(if grey { 0.0 } else { x.h }, x.s * 100.0, x.v * 100.0);
        ColorFilter { h, s, v, dh: COLOR_DH, ds: COLOR_DS, dv: COLOR_DV }
    }
    /// Whether one colour is inside the three ranges. A grey passes the hue only when every hue does.
    pub fn in_range(&self, rgb: [u8; 3]) -> bool {
        let x = ok_hsv(rgb);
        (self.dh >= 180 || (x.c >= GREY_CHROMA && hue_distance(x.h, self.h) <= self.dh as f64))
            && (self.ds >= 100 || (x.s - self.s / 100.0).abs() <= self.ds as f64 / 100.0)
            && (self.dv >= 100 || (x.v - self.v / 100.0).abs() <= self.dv as f64 / 100.0)
    }
    /// Whether the palette colours inside the ranges weigh at least `COVERAGE_MIN` percent of the palette.
    /// `weights`: the recorded share of each colour; without them ([`recorded_shares`]) the weights go by
    /// rank. An empty palette never matches.
    pub fn matches(&self, palette: &[[u8; 3]], weights: Option<&[u8]>) -> bool {
        let weights = weights.and_then(|w| recorded_shares(palette, w));
        let (mut inside, mut total) = (0u32, 0u32);
        for (i, c) in palette.iter().enumerate() {
            let w = weights.map_or_else(|| RANK_WEIGHTS.get(i).copied().unwrap_or(0), |w| w[i]) as u32;
            total += w;
            if w > 0 && self.in_range(*c) {
                inside += w;
            }
        }
        total > 0 && inside * 100 >= COVERAGE_MIN * total
    }
}

/// `weights` (an item's `palette_w`) if it says something about `palette`: one share per colour, not
/// all zero. Otherwise the shares are not recorded (an older item, or one an older app wrote again).
pub fn recorded_shares<'a>(palette: &[[u8; 3]], weights: &'a [u8]) -> Option<&'a [u8]> {
    (weights.len() == palette.len() && weights.iter().any(|&w| w > 0)).then_some(weights)
}

/// Which timestamp the date filter and the calendar count: the item's `added`, its `modified`
/// or its `taken` (the same values the sort orders use).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateBy {
    Added,
    Modified,
    /// The date taken from the file's metadata, written as if UTC (floating wall clock).
    Taken,
}

impl DateBy {
    pub fn stamp(self, it: &Item) -> i64 {
        match self {
            DateBy::Added => it.added,
            DateBy::Modified => it.modified,
            DateBy::Taken => it.taken,
        }
    }
}

/// The date filter (`filters.date`): a half-open range `[from, to)` of Unix ms on `by`.
/// A `null` bound is open. The web turns local calendar days into ms (`dateBounds` in
/// `web/js/1-core.js`: from 00:00 of the first day to 00:00 of the day after the last);
/// Rust knows no time zone. An item stamped 0 has no date and passes no date filter.
/// The phone's in-memory rule (`1f-source.js`) applies the same rule; both are pinned by
/// the same fixed vectors (`web/tests/fixtures/date_vectors.json`, `web/tests/tauri_adapter.mjs`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DateFilter {
    pub by: DateBy,
    #[serde(default)]
    pub from: Option<i64>,
    #[serde(default)]
    pub to: Option<i64>,
}

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Filters {
    pub tags: Vec<String>,
    pub folders: Vec<String>,
    pub shape: Option<ShapeFilter>,
    /// Any of these shapes (additive in v1: the web UI's filter chips pick
    /// several; with `shape` both must hold).
    pub shapes: Vec<ShapeFilter>,
    pub min_star: u8,
    pub exts: Vec<String>,
    /// The kind of entry (additive in v1; the web UI's filter).
    pub kind: Option<KindFilter>,
    /// Enough of the item's palette inside this colour's ranges (additive in v1; the web UI's colour filter).
    pub color: Option<ColorFilter>,
    /// Local-day range on `added` or `modified` (the web UI's date filter).
    pub date: Option<DateFilter>,
}

impl Filters {
    pub fn active(&self) -> bool {
        *self != Filters::default()
    }
}

/// One list of the grid: a view, the search words, the filters and the order.
/// On the wire: `{"view": "folder", "arg": "<id>", "search": "", "filters": {…}, "sort": "Added", "desc": true}`;
/// every field may be left out (`view` defaults to "all").
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default, try_from = "QueryWire")]
pub struct Query {
    #[serde(flatten)]
    pub view: View,
    pub search: String,
    pub filters: Filters,
    pub sort: SortBy,
    pub desc: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct QueryWire {
    view: Option<String>,
    arg: Option<serde_json::Value>,
    search: String,
    filters: Filters,
    sort: SortBy,
    desc: bool,
}

impl TryFrom<QueryWire> for Query {
    type Error = String;
    fn try_from(w: QueryWire) -> Result<Query, String> {
        let view = match w.view {
            None => View::All,
            Some(name) => {
                let mut m = serde_json::Map::new();
                m.insert("view".into(), name.into());
                if let Some(a) = w.arg {
                    m.insert("arg".into(), a);
                }
                serde_json::from_value(serde_json::Value::Object(m)).map_err(|e| e.to_string())?
            }
        };
        Ok(Query { view, search: w.search, filters: w.filters, sort: w.sort, desc: w.desc })
    }
}

/// Positions in `lib.items` of what `q` shows, in its order.
pub fn select(lib: &Library, q: &Query) -> Vec<usize> {
    let folder_set: Option<HashSet<String>> = match &q.view {
        View::Folder(f) => Some(lib.subtree(f).into_iter().collect()),
        _ => None,
    };
    let filter_folders: Vec<HashSet<String>> = q.filters.folders.iter().map(|f| lib.subtree(f).into_iter().collect()).collect();
    let words: Vec<String> = crate::names::nfc(&q.search.to_lowercase()).split_whitespace().map(|w| w.trim_start_matches('#').to_string()).collect();
    let f = &q.filters;
    let mut v: Vec<usize> = lib
        .items
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            if matches!(q.view, View::Trash) != it.deleted {
                return false;
            }
            let ok = match &q.view {
                View::Uncat => it.folders.is_empty(),
                View::Untagged => it.tags.is_empty(),
                View::Folder(_) => it.folders.iter().any(|x| folder_set.as_ref().map(|s| s.contains(x)).unwrap_or(false)),
                View::Tag(t) => it.tags.contains(t),
                _ => true,
            };
            if !ok {
                return false;
            }
            if !words.is_empty() {
                let mut hay = format!("{} {} {} {} {}", it.name, it.ext, it.tags.join(" "), it.annotation, it.url);
                if let Some(c) = &it.cite {
                    for s in std::iter::once(c.title.as_str())
                        .chain(c.author.iter().map(|a| if a.family.is_empty() { a.literal.as_str() } else { a.family.as_str() }))
                        .chain([c.container.as_str(), c.doi.as_str(), c.arxiv.as_str(), c.r#abstract.as_str()])
                    {
                        if !s.is_empty() {
                            hay.push(' ');
                            hay.push_str(s);
                        }
                    }
                }
                let hay = hay.to_lowercase();
                let hay = crate::names::nfc(&hay);
                if !words.iter().all(|w| hay.contains(w.as_str())) {
                    return false;
                }
            }
            if !f.tags.is_empty() && !f.tags.iter().all(|t| it.tags.contains(t)) {
                return false;
            }
            if !filter_folders.is_empty() && !filter_folders.iter().any(|s| it.folders.iter().any(|x| s.contains(x))) {
                return false;
            }
            if let Some(s) = f.shape {
                if !s.matches(it) {
                    return false;
                }
            }
            if !f.shapes.is_empty() && !f.shapes.iter().any(|s| s.matches(it)) {
                return false;
            }
            if it.star < f.min_star {
                return false;
            }
            if !f.exts.is_empty() && !f.exts.contains(&it.ext) {
                return false;
            }
            if let Some(k) = f.kind {
                if !k.matches(it) {
                    return false;
                }
            }
            if let Some(c) = &f.color {
                if !c.matches(&it.palette, Some(&it.palette_w)) {
                    return false;
                }
            }
            if let Some(d) = f.date {
                let ts = d.by.stamp(it);
                if ts == 0 || d.from.is_some_and(|from| ts < from) || d.to.is_some_and(|to| ts >= to) {
                    return false;
                }
            }
            true
        })
        .map(|(i, _)| i)
        .collect();
    let items = &lib.items;
    match &q.view {
        View::Random(seed) => {
            let key = |i: &usize| {
                let mut h = *seed ^ 0x9e3779b97f4a7c15;
                for b in items[*i].id.bytes() {
                    h = (h ^ b as u64).wrapping_mul(1099511628211);
                }
                h
            };
            v.sort_by_key(key);
        }
        View::Recent => {
            v.sort_by_key(|i| std::cmp::Reverse(items[*i].added));
            v.truncate(300);
        }
        // By name: each name lower-cased once, not in every comparison
        // (stable, ties keep their order as with the comparator below).
        _ if q.sort == SortBy::Name => {
            if q.desc {
                v.sort_by_cached_key(|i| std::cmp::Reverse(items[*i].name.to_lowercase()));
            } else {
                v.sort_by_cached_key(|i| items[*i].name.to_lowercase());
            }
        }
        // Items without a date taken go last whichever the direction (among them newest
        // `added` first, then `id`); dated items go by `taken`, `added`, `id`, reversed by `desc`.
        _ if q.sort == SortBy::Taken => {
            v.sort_by(|a, b| {
                let (x, y) = (&items[*a], &items[*b]);
                let (xd, yd) = (x.taken == 0, y.taken == 0);
                if xd != yd {
                    return if xd { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Less };
                }
                if xd {
                    return y.added.cmp(&x.added).then_with(|| x.id.cmp(&y.id));
                }
                let o = x.taken.cmp(&y.taken).then_with(|| x.added.cmp(&y.added)).then_with(|| x.id.cmp(&y.id));
                if q.desc {
                    o.reverse()
                } else {
                    o
                }
            });
        }
        _ => {
            v.sort_by(|a, b| {
                let (x, y) = (&items[*a], &items[*b]);
                let o = match q.sort {
                    SortBy::Added => x.added.cmp(&y.added),
                    SortBy::Name => x.name.to_lowercase().cmp(&y.name.to_lowercase()),
                    SortBy::Size => x.size.cmp(&y.size),
                    SortBy::Star => x.star.cmp(&y.star).then(x.added.cmp(&y.added)),
                    SortBy::Modified => x.modified.cmp(&y.modified),
                    SortBy::Pixels => (x.width as u64 * x.height as u64).cmp(&(y.width as u64 * y.height as u64)),
                    SortBy::Taken => std::cmp::Ordering::Equal, // handled above
                };
                if q.desc {
                    o.reverse()
                } else {
                    o
                }
            });
        }
    }
    v
}

/// The date histogram of one list (`date_hist`): the earliest and latest timestamps
/// (`None` when the list has none), the count of items without a date (`none`, stamped 0)
/// and, with ascending interval edges `bounds`, the count in each `[bounds[i], bounds[i+1])`.
/// Timestamps of 0 have no date and are left out of min/max and the counts.
#[derive(Clone, Default, Debug, PartialEq, Serialize)]
pub struct DateHist {
    pub min: Option<i64>,
    pub max: Option<i64>,
    /// Items stamped 0 under `by` (no date).
    pub none: usize,
    pub counts: Option<Vec<usize>>,
}

/// Count the timestamps of `list` under `by` (zero left out into `none`), sorted once and
/// swept with `bounds` once. `counts` is `None` without bounds, else one count per interval.
pub fn date_hist(lib: &Library, list: &[usize], by: DateBy, bounds: Option<&[i64]>) -> DateHist {
    let mut stamps: Vec<i64> = Vec::with_capacity(list.len());
    let mut none = 0usize;
    for &i in list {
        let t = by.stamp(&lib.items[i]);
        if t == 0 {
            none += 1;
        } else {
            stamps.push(t);
        }
    }
    stamps.sort_unstable();
    let min = stamps.first().copied();
    let max = stamps.last().copied();
    let counts = bounds.map(|b| {
        let mut counts = vec![0usize; b.len().saturating_sub(1)];
        if b.len() >= 2 {
            let mut k = 0;
            let last = b[b.len() - 1];
            for &ts in &stamps {
                if ts < b[0] {
                    continue;
                }
                if ts >= last {
                    break;
                }
                while ts >= b[k + 1] {
                    k += 1;
                }
                counts[k] += 1;
            }
        }
        counts
    });
    DateHist { min, max, none, counts }
}

/// The totals of one list (the inspector's "속성" without a selection).
#[derive(Clone, Copy, Default, Debug, PartialEq, Serialize)]
pub struct ListStats {
    pub count: usize,
    pub size: u64,
    /// Newest `added` (0: empty).
    pub last_added: i64,
}

impl ListStats {
    pub fn of(lib: &Library, list: &[usize]) -> ListStats {
        let mut s = ListStats { count: list.len(), ..Default::default() };
        for &i in list {
            let it = &lib.items[i];
            s.size += it.size;
            s.last_added = s.last_added.max(it.added);
        }
        s
    }
}

/// The numbers beside the views, folders, tags and file types (live items).
#[derive(Clone, Default, Debug, PartialEq, Serialize)]
pub struct Counts {
    pub all: usize,
    pub uncat: usize,
    pub untagged: usize,
    pub trash: usize,
    /// Every tag with its use count, sorted by name (as `Library::tag_counts`).
    pub tags: Vec<(String, usize)>,
    /// File extensions with their counts, sorted ("" = none).
    pub exts: Vec<(String, usize)>,
    /// Folder id → items in it or in any folder below it.
    pub folders: HashMap<String, usize>,
    /// Folder id → it has sub-folders.
    #[serde(skip)]
    pub has_kids: HashSet<String>,
}

impl Counts {
    pub fn of(lib: &Library) -> Counts {
        let parent: HashMap<&str, Option<&str>> = lib.folders.iter().map(|f| (f.id.as_str(), f.parent.as_deref())).collect();
        let mut c = Counts { has_kids: lib.folders.iter().filter_map(|f| f.parent.clone()).collect(), ..Default::default() };
        let mut tags: BTreeMap<&str, usize> = BTreeMap::new();
        let mut exts: BTreeMap<&str, usize> = BTreeMap::new();
        let mut folders: HashMap<&str, usize> = HashMap::new();
        let mut seen: Vec<&str> = Vec::new();
        for it in &lib.items {
            if it.deleted {
                c.trash += 1;
                continue;
            }
            c.all += 1;
            c.uncat += it.folders.is_empty() as usize;
            c.untagged += it.tags.is_empty() as usize;
            for t in &it.tags {
                *tags.entry(t).or_default() += 1;
            }
            *exts.entry(&it.ext).or_default() += 1;
            // Each folder on the way up from any of its folders, once.
            seen.clear();
            for f in &it.folders {
                let mut cur = Some(f.as_str());
                let mut depth = 0;
                while let Some(x) = cur {
                    if depth > 64 || seen.contains(&x) || !parent.contains_key(x) {
                        break;
                    }
                    seen.push(x);
                    cur = parent[x];
                    depth += 1;
                }
            }
            for x in &seen {
                *folders.entry(x).or_default() += 1;
            }
        }
        c.tags = tags.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        c.exts = exts.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        c.folders = folders.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        c
    }
    pub fn folder(&self, id: &str) -> usize {
        self.folders.get(id).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gleanash_shared::{Cite, CiteName, Folder};

    fn lib() -> Library {
        let f = |id: &str, p: Option<&str>| Folder { id: id.into(), name: id.into(), parent: p.map(Into::into), ..Default::default() };
        let it = |id: &str, fs: &[&str], tags: &[&str], ext: &str, deleted: bool| Item { id: id.into(), name: id.into(), ext: ext.into(), folders: fs.iter().map(|x| x.to_string()).collect(), tags: tags.iter().map(|x| x.to_string()).collect(), deleted, added: id.len() as i64, ..Default::default() };
        let mut l = Library {
            folders: vec![f("a", None), f("b", Some("a")), f("c", Some("b")), f("d", None)],
            items: vec![it("1", &["b", "c"], &["x"], "jpg", false), it("22", &["d"], &[], "png", false), it("333", &[], &["x", "y"], "jpg", false), it("4444", &["c"], &["y"], "jpg", true)],
            ..Default::default()
        };
        l.reindex();
        l
    }

    #[test]
    fn counts_match_the_per_folder_scan() {
        let l = lib();
        let c = Counts::of(&l);
        assert_eq!((c.all, c.uncat, c.untagged, c.trash), (3, 1, 1, 1));
        assert_eq!(c.tags, l.tag_counts());
        assert_eq!(c.exts, vec![("jpg".to_string(), 2), ("png".to_string(), 1)]);
        for f in &l.folders {
            let ids: HashSet<String> = l.subtree(&f.id).into_iter().collect();
            let n = l.items.iter().filter(|i| !i.deleted && i.folders.iter().any(|x| ids.contains(x))).count();
            assert_eq!(c.folder(&f.id), n, "folder {}", f.id);
        }
        assert!(c.has_kids.contains("a") && c.has_kids.contains("b") && !c.has_kids.contains("c"));
    }

    #[test]
    fn select_views_and_order() {
        let l = lib();
        let ids = |q: &Query| select(&l, q).into_iter().map(|i| l.items[i].id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&Query { desc: true, ..Default::default() }), ["333", "22", "1"]);
        assert_eq!(ids(&Query { view: View::Folder("a".into()), ..Default::default() }), ["1"]);
        assert_eq!(ids(&Query { view: View::Trash, ..Default::default() }), ["4444"]);
        assert_eq!(ids(&Query { search: "#y".into(), ..Default::default() }), ["333"]);
        assert_eq!(ids(&Query { filters: Filters { exts: vec!["png".into()], ..Default::default() }, ..Default::default() }), ["22"]);
        let q: Query = serde_json::from_str(r#"{"view":"folder","arg":"d","sort":"Name"}"#).unwrap();
        assert_eq!(ids(&q), ["22"]);
    }

    #[test]
    fn search_reads_cite_fields_and_keeps_the_rest() {
        let mut l = lib();
        let ids = |l: &Library, s: &str| {
            let q = Query { search: s.into(), ..Default::default() };
            let mut v: Vec<String> = select(l, &q).into_iter().map(|i| l.items[i].id.clone()).collect();
            v.sort();
            v
        };
        // Without `cite` the haystack is the same as before.
        assert_eq!(ids(&l, "1"), ["1"]);
        assert_eq!(ids(&l, "x"), ["1", "333"]);
        l.items[1].cite = Some(Cite {
            r#type: "article-journal".into(),
            title: "Attention Is All You Need".into(),
            author: vec![CiteName { family: "Vaswani".into(), ..Default::default() }, CiteName { literal: "OpenAI".into(), ..Default::default() }],
            container: "NeurIPS".into(),
            doi: "10.5555/xyz".into(),
            arxiv: "1706.03762".into(),
            r#abstract: "dominant sequence transduction".into(),
            ..Default::default()
        });
        for q in ["attention", "vaswani", "openai", "neurips", "10.5555/xyz", "1706.03762", "transduction"] {
            assert_eq!(ids(&l, q), ["22"], "search {q}");
        }
        assert_eq!(ids(&l, "nothing"), Vec::<String>::new());
        assert_eq!(ids(&l, "jpg"), ["1", "333"], "items without cite and old fields still match");
        assert_eq!(ids(&l, "png"), ["22"]);
    }

    #[test]
    fn combined_filters() {
        let mut l = lib();
        // 1: 300×200 landscape, 22: 100×300 portrait, 333: 400×400 square
        for (i, (w, h, star)) in [(300, 200, 5u8), (100, 300, 3), (400, 400, 4)].into_iter().enumerate() {
            l.items[i].width = w;
            l.items[i].height = h;
            l.items[i].star = star;
        }
        let ids = |f: &str| {
            let q: Query = serde_json::from_str(&format!(r#"{{"filters":{f}}}"#)).unwrap();
            let mut v: Vec<String> = select(&l, &q).into_iter().map(|i| l.items[i].id.clone()).collect();
            v.sort();
            v
        };
        assert_eq!(ids(r#"{"shapes":["landscape","square"]}"#), ["1", "333"]);
        assert_eq!(ids(r#"{"shapes":["portrait"],"min_star":3}"#), ["22"]);
        assert_eq!(ids(r#"{"shapes":["landscape","square"],"min_star":5}"#), ["1"]);
        assert_eq!(ids(r#"{"tags":["x"],"exts":["jpg"],"shapes":["square"]}"#), ["333"]);
        assert_eq!(ids(r#"{"folders":["a"],"tags":["x"]}"#), ["1"]);
        assert_eq!(ids(r#"{"folders":["a","d"],"min_star":3}"#), ["1", "22"]);
        assert_eq!(ids(r#"{"shape":"landscape","shapes":["square"]}"#), Vec::<String>::new());
        // Absent fields: everything live (the v1 form without `shapes` still parses).
        assert_eq!(ids(r#"{"shape":null,"min_star":0}"#), ["1", "22", "333"]);
    }

    /// 50,000 items, every filter at once: one pass, no per-item allocation
    /// beyond the search haystack (the dispatcher's `list` sorts once per query).
    #[test]
    fn filters_at_50k() {
        let folders = vec![Folder { id: "a".into(), name: "a".into(), ..Default::default() }, Folder { id: "b".into(), name: "b".into(), parent: Some("a".into()), ..Default::default() }];
        let items: Vec<Item> = (0..50_000)
            .map(|i| Item {
                id: format!("i{i}"),
                name: format!("n{i}"),
                ext: ["jpg", "png", "gif"][i % 3].into(),
                width: 100 + (i % 7) as u32 * 50,
                height: 100 + (i % 5) as u32 * 60,
                star: (i % 6) as u8,
                tags: if i % 4 == 0 { vec!["x".into(), "y".into()] } else { vec!["y".into()] },
                folders: if i % 10 == 0 { vec!["b".into()] } else { vec![] },
                added: i as i64,
                modified: i as i64 * 2,
                ..Default::default()
            })
            .collect();
        let mut l = Library { folders, items, ..Default::default() };
        l.reindex();
        let q: Query = serde_json::from_str(r#"{"filters":{"tags":["x"],"folders":["a"],"shapes":["landscape","square"],"min_star":2,"exts":["jpg","png"],"date":{"by":"added","from":1000,"to":40000}},"desc":true}"#).unwrap();
        let t = std::time::Instant::now();
        let v = select(&l, &q);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let want: Vec<usize> = (0..50_000usize)
            .rev()
            .filter(|&i| {
                let it = &l.items[i];
                i >= 1000 && i < 40000 && i % 4 == 0 && i % 10 == 0 && it.star >= 2 && it.ext != "gif" && (ShapeFilter::Landscape.matches(it) || ShapeFilter::Square.matches(it))
            })
            .collect();
        assert_eq!(v, want);
        assert!(!v.is_empty());
        // Generous (debug build, a loaded machine): the point is O(items), not a micro-benchmark.
        assert!(ms < 2000.0, "{ms} ms");
        let h = date_hist(&l, &v, DateBy::Added, Some(&[1000, 20000, 40000]));
        let stamps: Vec<i64> = v.iter().map(|&i| l.items[i].added).collect();
        assert_eq!(h.min, stamps.iter().min().copied());
        assert_eq!(h.max, stamps.iter().max().copied());
        assert_eq!(h.counts.as_ref().unwrap().iter().sum::<usize>(), v.len());
    }

    #[test]
    fn date_filter_in_select() {
        let mut l = lib();
        l.items[0].added = 1000;
        l.items[0].modified = 9000;
        l.items[1].added = 0;
        l.items[1].modified = 1000;
        l.items[2].added = 2000;
        l.items[2].modified = 3000;
        let ids = |l: &Library, f: &str| {
            let q: Query = serde_json::from_str(&format!(r#"{{"filters":{f}}}"#)).unwrap();
            let mut v: Vec<String> = select(l, &q).into_iter().map(|i| l.items[i].id.clone()).collect();
            v.sort();
            v
        };
        assert_eq!(ids(&l, r#"{"date":{"by":"added","from":1000,"to":2000}}"#), ["1"]);
        assert_eq!(ids(&l, r#"{"date":{"by":"added","from":null,"to":2000}}"#), ["1"]);
        assert_eq!(ids(&l, r#"{"date":{"by":"added","from":0,"to":null}}"#), ["1", "333"]);
        assert_eq!(ids(&l, r#"{"date":{"by":"added","from":2000}}"#), ["333"]);
        // An item stamped 0 has no date: out of open ranges too.
        assert_eq!(ids(&l, r#"{"date":{"by":"added","from":null,"to":null}}"#), ["1", "333"]);
        assert_eq!(ids(&l, r#"{"date":{"by":"modified","from":null,"to":null}}"#), ["1", "22", "333"]);
        l.items[2].modified = 0;
        assert_eq!(ids(&l, r#"{"date":{"by":"modified","from":null,"to":null}}"#), ["1", "22"]);
        // Taken: the floating wall-clock field, 0 = no date.
        l.items[0].taken = 5000;
        l.items[1].taken = 0;
        l.items[2].taken = 4000;
        assert_eq!(ids(&l, r#"{"date":{"by":"taken","from":null,"to":null}}"#), ["1", "333"]);
        assert_eq!(ids(&l, r#"{"date":{"by":"taken","from":4000,"to":5000}}"#), ["333"]);
        assert_eq!(ids(&l, r#"{"date":{"by":"taken","from":5000,"to":null}}"#), ["1"]);
        assert_eq!(ids(&l, r#"{"tags":["y"],"date":{"by":"taken","from":0,"to":5000}}"#), ["333"]);
        // Combined with other filters (all must hold) and absent = no date filter.
        assert_eq!(ids(&l, r#"{"tags":["x"],"date":{"by":"added","from":1000,"to":2000}}"#), ["1"]);
        assert_eq!(ids(&l, r#"{"tags":["x"],"date":{"by":"added","from":2000,"to":3000}}"#), ["333"]);
        assert_eq!(ids(&l, r#"{"date":null}"#), ["1", "22", "333"]);
        // The wire form needs `by`; unknown values are refused.
        assert!(serde_json::from_str::<Filters>(r#"{"date":{"from":0}}"#).is_err());
        assert!(serde_json::from_str::<Filters>(r#"{"date":{"by":"created","from":0}}"#).is_err());
        assert!(Filters { date: Some(DateFilter { by: DateBy::Added, from: Some(0), to: None }), ..Default::default() }.active());
    }

    #[test]
    fn date_hist_counts() {
        let mut l = lib();
        l.items[0].added = 100;
        l.items[1].added = 0;
        l.items[2].added = 250;
        let list = select(&l, &Query::default());
        let h = date_hist(&l, &list, DateBy::Added, None);
        assert_eq!((h.min, h.max, h.none, h.counts), (Some(100), Some(250), 1, None));
        let h = date_hist(&l, &list, DateBy::Added, Some(&[0, 100, 200, 300]));
        assert_eq!(h.counts, Some(vec![0, 1, 1]));
        let h = date_hist(&l, &list, DateBy::Added, Some(&[100, 200, 300]));
        assert_eq!(h.counts, Some(vec![1, 1]));
        // 0 has no date: never in min/max or a count, only in `none`.
        let h = date_hist(&l, &list, DateBy::Added, Some(&[0, 1]));
        assert_eq!((h.counts, h.none), (Some(vec![0]), 1));
        // Taken: same rule on `taken`, its own zero count.
        l.items[0].taken = 100;
        l.items[1].taken = 0;
        l.items[2].taken = 0;
        let h = date_hist(&l, &list, DateBy::Taken, Some(&[0, 50, 200]));
        assert_eq!((h.min, h.max, h.none, h.counts), (Some(100), Some(100), 2, Some(vec![0, 1])));
        // Empty list, and bounds shorter than two.
        let h = date_hist(&l, &[], DateBy::Modified, Some(&[0, 10]));
        assert_eq!((h.min, h.max, h.none, h.counts), (None, None, 0, Some(vec![0])));
        assert_eq!(date_hist(&l, &list, DateBy::Added, Some(&[0])).counts, Some(vec![]));
    }

    /// The fixed vectors of the date filter and `date_hist`, shared with `web/tests/tauri_adapter.mjs`:
    /// both must select the same items and count the same days (open ranges, the end day included,
    /// 0 timestamps left out, DST days built by the web's `dateBounds` in America/New_York).
    #[test]
    fn date_vectors() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../web/tests/fixtures/date_vectors.json")).unwrap();
        let items: Vec<Item> = serde_json::from_value(v["items"].clone()).unwrap();
        let mut l = Library { items, ..Default::default() };
        l.reindex();
        for c in v["cases"].as_array().unwrap() {
            let f: DateFilter = serde_json::from_value(c["wire"].clone()).unwrap();
            assert_eq!(serde_json::to_value(f).unwrap(), c["wire"], "{c}");
            let q = Query { filters: Filters { date: Some(f), ..Default::default() }, ..Default::default() };
            let mut ids: Vec<String> = select(&l, &q).into_iter().map(|i| l.items[i].id.clone()).collect();
            ids.sort();
            let want: Vec<String> = c["ids"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
            assert!(want.len() == ids.len() && ids == want, "{c}: got {ids:?}");
        }
        for c in v["hist"].as_array().unwrap() {
            let filters: Filters = serde_json::from_value(c["filters"].clone()).unwrap();
            let by: DateBy = serde_json::from_value(c["by"].clone()).unwrap();
            let q = Query { filters, ..Default::default() };
            let list = select(&l, &q);
            let bounds: Option<Vec<i64>> = serde_json::from_value(c["bounds"].clone()).unwrap();
            let h = date_hist(&l, &list, by, bounds.as_deref());
            assert_eq!(h.min, c["min"].as_i64(), "{c}");
            assert_eq!(h.max, c["max"].as_i64(), "{c}");
            assert_eq!(h.none, c["none"].as_u64().unwrap() as usize, "{c}");
            let want: Option<Vec<usize>> = serde_json::from_value(c["counts"].clone()).unwrap();
            assert_eq!(h.counts, want, "{c}");
        }
        for c in v["sorts"].as_array().unwrap() {
            let q: Query = serde_json::from_value(c["wire"].clone()).unwrap();
            assert_eq!(q.sort, SortBy::Taken, "{c}");
            let ids: Vec<String> = select(&l, &q).into_iter().map(|i| l.items[i].id.clone()).collect();
            let want: Vec<String> = c["ids"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
            assert!(ids == want, "{c}: got {ids:?}");
        }
    }

    /// The fixed vectors of the colour filter, shared with `web/tests/tauri_adapter.mjs`: the phone's
    /// in-memory rule must give the same answers.
    #[test]
    fn color_vectors() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../web/tests/fixtures/color_vectors.json")).unwrap();
        let cases = v["cases"].as_array().unwrap();
        assert!(cases.len() >= 10);
        for c in cases {
            let f: ColorFilter = serde_json::from_value(c["color"].clone()).unwrap();
            let palette: Vec<[u8; 3]> = serde_json::from_value(c["palette"].clone()).unwrap();
            let weights: Option<Vec<u8>> = serde_json::from_value(c["weights"].clone()).unwrap();
            assert_eq!(f.matches(&palette, weights.as_deref()), c["match"].as_bool().unwrap(), "{c}");
        }
        // The old value and what it becomes (and the new one, brought into range).
        let values = v["values"].as_array().unwrap();
        assert!(values.len() >= 5);
        for c in values {
            let f: ColorFilter = serde_json::from_value(c["in"].clone()).unwrap();
            // Number by number: the file writes whole values without ".0".
            let got = serde_json::to_value(f).unwrap();
            for k in ["h", "s", "v", "dh", "ds", "dv"] {
                assert_eq!(got[k].as_f64(), c["out"][k].as_f64(), "{k}: {c}");
            }
        }
        // The cusp table: the same numbers in both, to four places.
        let close = |a: f64, b: &serde_json::Value| (a - b.as_f64().unwrap()).abs() < 5e-5;
        for p in v["pure"].as_array().unwrap() {
            let rgb: [u8; 3] = serde_json::from_value(p["rgb"].clone()).unwrap();
            let x = ok_hsv(rgb);
            assert!(close(x.h, &p["h"]) && close(x.v, &p["l"]) && close(x.c, &p["c"]) && x.s > 0.9999, "{p}: {x:?}");
            let (l, c) = ok_cusp(x.h);
            assert!(close(l, &p["l"]) && close(c, &p["c"]), "{p}: cusp {l} {c}");
        }
        for p in v["cusp"].as_array().unwrap() {
            let (l, c) = ok_cusp(p["h"].as_f64().unwrap());
            assert!(close(l, &p["l"]) && close(c, &p["c"]), "{p}: {l} {c}");
        }
        // OKLab of the corners.
        let w = ok_hsv([255; 3]);
        assert!((w.v - 1.0).abs() < 1e-6 && w.c < 1e-6, "{w:?}");
        assert_eq!((ok_hsv([0; 3]).v, ok_hsv([0; 3]).c), (0.0, 0.0));
    }

    #[test]
    fn color_filter_in_select() {
        let mut l = lib();
        // 1: mostly red with some black, 22: blue, 333: no palette (a missing preview), 4444 is in the trash.
        l.items[0].palette = vec![[250, 10, 10], [10, 10, 10]];
        l.items[1].palette = vec![[0, 0, 255]];
        let ids = |f: &str| {
            let q: Query = serde_json::from_str(&format!(r#"{{"filters":{f}}}"#)).unwrap();
            let mut v: Vec<String> = select(&l, &q).into_iter().map(|i| l.items[i].id.clone()).collect();
            v.sort();
            v
        };
        assert_eq!(ids(r#"{"color":{"h":29,"s":100,"v":63,"dh":30,"ds":35,"dv":35}}"#), ["1"]);
        assert_eq!(ids(r#"{"color":{"h":264,"s":100,"v":45}}"#), ["22"]);
        // Every axis at its maximum: whatever has a palette.
        assert_eq!(ids(r#"{"color":{"h":0,"s":0,"v":0,"dh":180,"ds":100,"dv":100}}"#), ["1", "22"]);
        // The old value still works (its accuracy is dropped).
        assert_eq!(ids(r#"{"color":{"rgb":[255,0,0],"acc":100}}"#), ["1"]);
        assert_eq!(ids(r#"{"color":{"rgb":[0,0,255]}}"#), ["22"]);
        // Recorded shares decide where they are there: blue first by rank, but only a tenth of the picture.
        let mut shared = lib();
        shared.items[0].palette = vec![[0, 0, 255], [250, 10, 10]];
        shared.items[1].palette = vec![[0, 0, 255], [250, 10, 10]];
        shared.items[0].palette_w = vec![10, 90];
        let q: Query = serde_json::from_str(r#"{"filters":{"color":{"rgb":[0,0,255]}}}"#).unwrap();
        assert_eq!(select(&shared, &q).into_iter().map(|i| shared.items[i].id.as_str()).collect::<Vec<_>>(), ["22"]);
        // Combines with the other filters (all must hold); `null` and absent are no filter.
        assert_eq!(ids(r#"{"color":{"rgb":[255,0,0]},"exts":["png"]}"#), Vec::<String>::new());
        assert_eq!(ids(r#"{"color":null}"#), ["1", "22", "333"]);
        assert!(Filters { color: Some(ColorFilter::from_rgb([1, 2, 3])), ..Default::default() }.active());
        // Neither form: refused.
        assert!(serde_json::from_str::<ColorFilter>(r#"{"h":1}"#).is_err());
        assert!(serde_json::from_str::<ColorFilter>(r#"{"rgb":[1,2,300]}"#).is_err());
    }

    #[test]
    fn kind_filter() {
        let mut l = lib();
        l.items[0].mime = "video/mp4".into();
        l.items[0].fk = "k".into();
        l.items[1].fk = "k".into();
        l.items[2].url = "https://example.com/a.jpg".into(); // address-only: no file key
        let ids = |l: &Library, k: &str| {
            let q: Query = serde_json::from_str(&format!(r#"{{"filters":{{"kind":"{k}"}}}}"#)).unwrap();
            let mut v: Vec<String> = select(l, &q).into_iter().map(|i| l.items[i].id.clone()).collect();
            v.sort();
            v
        };
        assert_eq!(ids(&l, "video"), ["1"]);
        assert_eq!(ids(&l, "link"), ["333"]);
        assert_eq!(ids(&l, "image"), ["22"]);
        // An audio file is its own kind and no longer an "image" (an audio clip too: it has the original's type).
        l.items[1].mime = "audio/mpeg".into();
        l.items[1].ext = "mp3".into();
        assert_eq!(ids(&l, "audio"), ["22"]);
        assert_eq!(ids(&l, "image"), Vec::<String>::new());
        assert_eq!(ids(&l, "video"), ["1"]);
        // A board is its own kind and no "image".
        l.items[1].mime = "application/x-gleanash-board".into();
        l.items[1].ext = "board".into();
        l.items[1].board = Some(Default::default());
        assert_eq!(ids(&l, "board"), ["22"]);
        assert_eq!(ids(&l, "image"), Vec::<String>::new());
    }
}
