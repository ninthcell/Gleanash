//! A built-in sample library (drawn pictures, no files), used to look around
//! without a server and for the --screenshot check.

use crate::i18n::tr;
use crate::backend::{Job, Reply};
use gleanash_shared::*;
use crate::backend::Image;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A file name made from an item's name (which any device of the library
/// may have set): no path separators or characters Windows refuses, no
/// invisible format characters, not a reserved device name (`CON`, `NUL.jpg`
/// …), at most 120 characters.
pub fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|&c| !is_format_char(c))
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c })
        .collect();
    // Windows drops dots and spaces at the end of a name: none is left to hide the real ending.
    let edge = |c: char| c == '.' || c.is_whitespace();
    let mut s = s.trim_matches(edge).to_string();
    if s.chars().count() > 120 {
        // Keep the extension.
        let ext: String = s.rfind('.').map(|i| s[i..].to_string()).filter(|e| e.chars().count() <= 12).unwrap_or_default();
        let stem: String = s.chars().take(120 - ext.chars().count()).collect();
        s = format!("{}{ext}", stem.trim_end_matches(edge));
    }
    let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    // `COM0`…`COM9` and `COM¹`…`COM³` (the same for `LPT`).
    let numbered = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|n| {
        let mut n = n.chars();
        matches!((n.next(), n.next()), (Some('0'..='9' | '¹' | '²' | '³'), None))
    });
    let reserved = numbered || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$");
    if s.is_empty() {
        "file".into()
    } else if reserved {
        format!("_{s}")
    } else {
        s
    }
}

/// Unicode's general category Cf (format characters, Unicode 16). The bidirectional ones among them make a
/// name read as another: `photo<U+202E>gpj.exe` shows as `photoexe.jpg`.
fn is_format_char(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{180e}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}'
        | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}')
}

/// Extensions Explorer reads by itself (links, saved searches, libraries, themes): showing the folder or one
/// double click reaches wherever the file says.
const SHELL_EXTS: &[&str] = &["lnk", "url", "scf", "library-ms", "search-ms", "searchconnector-ms", "website", "pif", "theme", "themepack", "desktopthemepack"];

/// [`safe_name`] for a file that holds an item's bytes: a [`SHELL_EXTS`] extension gets `.txt` after it
/// The link files the exports write themselves are checked instead (`export::shortcut`).
pub fn safe_file_name(name: &str) -> String {
    let s = safe_name(name);
    match s.rsplit_once('.') {
        Some((_, e)) if SHELL_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)) => format!("{s}.txt"),
        _ => s,
    }
}

/// Up to 6 main colours, most common first, and the share of the picture of
/// each ([`palette_weights`]).
pub fn palette(img: &image::DynamicImage) -> (Vec<[u8; 3]>, Vec<u8>) {
    let small = img.thumbnail(48, 48).to_rgba8();
    let mut bins: Vec<(u32, [u32; 3])> = vec![(0, [0; 3]); 512];
    for p in small.pixels() {
        if p[3] < 128 {
            continue;
        }
        let k = ((p[0] as usize >> 5) << 6) | ((p[1] as usize >> 5) << 3) | (p[2] as usize >> 5);
        bins[k].0 += 1;
        for i in 0..3 {
            bins[k].1[i] += p[i] as u32;
        }
    }
    let mut v: Vec<(u32, [u8; 3])> = bins
        .into_iter()
        .filter(|b| b.0 > 0)
        .map(|(n, s)| (n, [(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8]))
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out: Vec<[u8; 3]> = Vec::new();
    for (_, c) in v {
        if out.iter().all(|o| (0..3).map(|i| (o[i] as i32 - c[i] as i32).abs()).sum::<i32>() > 60) {
            out.push(c);
        }
        if out.len() >= 6 {
            break;
        }
    }
    let weights = palette_weights(small.pixels().map(|p| p.0), &out);
    (out, weights)
}

/// The shares of a palette recorded earlier, counted again on a preview of
/// the picture (the back-fill of items without them): sampled as [`palette`]
/// does, the colours themselves kept. Empty: the preview cannot be read, or
/// has no opaque pixel.
pub fn shares_of_preview(bytes: &[u8], palette: &[[u8; 3]]) -> Vec<u8> {
    let Ok(img) = image::load_from_memory(bytes) else { return Vec::new() };
    palette_weights(img.thumbnail(48, 48).to_rgba8().pixels().map(|p| p.0), palette)
}

/// The share (percent, summing to 100) of each colour of `palette`: every pixel
/// with alpha >= 128 goes to the nearest colour (RGB L1; the first of equals).
/// Rounding is by largest remainder (down, then one more to the largest
/// remainders, the first of equals). `paletteWeights` in `web/js/1-core.js` does
/// the same (shared vectors: `web/tests/fixtures/color_vectors.json` "shares").
pub fn palette_weights(pixels: impl Iterator<Item = [u8; 4]>, palette: &[[u8; 3]]) -> Vec<u8> {
    let mut count = vec![0u64; palette.len()];
    for p in pixels.filter(|p| p[3] >= 128) {
        let dist = |c: &[u8; 3]| (0..3).map(|i| (c[i] as i32 - p[i] as i32).abs()).sum::<i32>();
        if let Some(k) = (0..palette.len()).min_by_key(|&k| dist(&palette[k])) {
            count[k] += 1;
        }
    }
    let n: u64 = count.iter().sum();
    if n == 0 {
        return Vec::new();
    }
    let mut out: Vec<u8> = count.iter().map(|c| (c * 100 / n) as u8).collect();
    let left = 100 - out.iter().map(|&w| w as usize).sum::<usize>();
    let mut order: Vec<usize> = (0..count.len()).collect();
    order.sort_by_key(|&k| std::cmp::Reverse(count[k] * 100 % n)); // stable: the first of equals
    for &k in order.iter().take(left) {
        out[k] += 1;
    }
    out
}

pub struct Demo {
    pub lib: Library,
    uploads: HashMap<String, Image>,
    next: u64,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn f(&mut self) -> f32 {
        (self.next() % 10_000) as f32 / 10_000.0
    }
    fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[(self.next() % v.len() as u64) as usize]
    }
}

fn seed_of(id: &str) -> u64 {
    let mut h: u64 = 1469598103934665603;
    for c in id.bytes() {
        h = (h ^ c as u64).wrapping_mul(1099511628211);
    }
    h | 1
}

/// Scene colours: (sky top, sky bottom, ground, sun)
const MOODS: [([u8; 3], [u8; 3], [u8; 3], [u8; 3]); 8] = [
    ([0x23, 0x3a, 0x6e], [0xf2, 0x9e, 0x6b], [0x2b, 0x24, 0x3d], [0xff, 0xd8, 0x8a]),
    ([0x6f, 0xb7, 0xf0], [0xd8, 0xf0, 0xff], [0x4f, 0x8f, 0x5a], [0xff, 0xf6, 0xd0]),
    ([0x14, 0x16, 0x2e], [0x45, 0x2a, 0x6b], [0x0d, 0x0e, 0x1c], [0xe9, 0xe4, 0xff]),
    ([0xf7, 0xc6, 0xd9], [0xfd, 0xeb, 0xd3], [0xa8, 0x6a, 0x8e], [0xff, 0xff, 0xff]),
    ([0x0e, 0x4d, 0x5c], [0x5c, 0xc4, 0xc0], [0x08, 0x2f, 0x3a], [0xf4, 0xff, 0xe0]),
    ([0xe8, 0x6a, 0x33], [0xf6, 0xd1, 0x6b], [0x5a, 0x2a, 0x1a], [0xff, 0xf3, 0xc4]),
    ([0x2d, 0x2f, 0x36], [0x8c, 0x93, 0xa3], [0x1b, 0x1c, 0x21], [0xd6, 0xdb, 0xe6]),
    ([0x9f, 0xd8, 0x9b], [0xf3, 0xf9, 0xd2], [0x3e, 0x7d, 0x4c], [0xff, 0xff, 0xe8]),
];

/// Draw a simple landscape for an item (deterministic from its id).
pub fn draw(id: &str, w: u32, h: u32) -> image::RgbaImage {
    let mut r = Rng(seed_of(id));
    let (top, bot, ground, sun) = *r.pick(&MOODS);
    let sun_x = 0.2 + r.f() * 0.6;
    let sun_y = 0.2 + r.f() * 0.3;
    let sun_r = 0.06 + r.f() * 0.08;
    let ridges: Vec<(f32, f32, f32)> = (0..3).map(|i| (0.45 + i as f32 * 0.12 + r.f() * 0.06, 2.0 + r.f() * 6.0, r.f() * std::f32::consts::TAU)).collect();
    let mut img = image::RgbaImage::new(w, h);
    let mix = |a: [u8; 3], b: [u8; 3], t: f32| -> [u8; 3] {
        [
            (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t) as u8,
            (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t) as u8,
            (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t) as u8,
        ]
    };
    let aspect = w as f32 / h as f32;
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let mut c = mix(top, bot, v.powf(0.8));
            let d = (((u - sun_x) * aspect).powi(2) + (v - sun_y).powi(2)).sqrt();
            if d < sun_r {
                c = sun;
            } else if d < sun_r * 2.2 {
                c = mix(c, sun, 0.25 * (1.0 - (d - sun_r) / (sun_r * 1.2)));
            }
            for (i, (base, freq, phase)) in ridges.iter().enumerate() {
                let hgt = base + 0.05 * (u * freq + phase).sin() + 0.02 * (u * freq * 3.1 + phase).sin();
                if v > hgt {
                    let t = (i as f32 + 1.0) / ridges.len() as f32;
                    c = mix(mix(bot, ground, 0.55), ground, t);
                }
            }
            img.put_pixel(x, y, image::Rgba([c[0], c[1], c[2], 255]));
        }
    }
    img
}

fn to_color_image(img: &image::RgbaImage) -> Image {
    Image { size: [img.width() as usize, img.height() as usize], rgba: img.as_raw().clone() }
}

impl Demo {
    pub fn new() -> Demo {
        let base = 1_769_904_000_000i64; // 2026-02-01
        let folder = |id: &str, name: &str, parent: Option<&str>| Folder {
            id: id.into(),
            name: name.into(),
            parent: parent.map(|p| p.to_string()),
            color: String::new(),
            created: base,
            lock: None,
        };
        let folders = vec![
            folder("f-ill", tr("일러스트"), None),
            folder("f-bg", tr("배경 레퍼런스"), Some("f-ill")),
            folder("f-char", tr("캐릭터"), Some("f-ill")),
            folder("f-color", tr("색감"), Some("f-ill")),
            folder("f-sky", tr("하늘과 노을"), Some("f-ill")),
            folder("f-photo", tr("사진"), None),
            folder("f-ui", tr("UI 디자인"), None),
            folder("f-tex", tr("텍스처"), None),
            // A folder with its own password (its pictures stay hidden in the demo).
            Folder { id: "f-private".into(), name: tr("비공개").into(), created: base, lock: Some(FolderLock { salt: String::new(), iter: 1, check: String::new() }), ..Default::default() },
        ];
        let names = [
            "sunset_ridge_01", "harbor_morning", "night_sky_study", "pastel_hills", "lagoon_concept", "desert_glow",
            "storm_front", "spring_valley", tr("노을 스케치"), "mountain_lineup", "dawn_layers", "violet_dusk",
            "coastline_wide", "forest_edge", "cloud_study_03", "afterglow", "minimal_landscape", "valley_mist",
            "red_canyon", "moonrise", "panorama_02", "sea_breeze", "high_plains", "twilight_town",
        ];
        let sizes: [(u32, u32); 12] = [
            (1803, 1013), (1714, 1013), (1711, 949), (568, 1010), (574, 1017), (740, 417), (1024, 1284), (1280, 1526),
            (960, 800), (960, 800), (2560, 1440), (2560, 1440),
        ];
        let exts = ["jpg", "png", "jpg", "png", "webp", "jpg"];
        let tag_pool = [tr("노을"), tr("배경"), tr("레퍼런스"), tr("컬러"), tr("풍경"), tr("하늘"), tr("밤"), tr("산")];
        let mut r = Rng(0x5eed_1234_abcd);
        let mut items = Vec::new();
        for (i, n) in names.iter().enumerate() {
            let (w, h) = sizes[i % sizes.len()];
            let id = format!("demo{i:02}");
            let ext = exts[i % exts.len()].to_string();
            let folders = match i % 6 {
                0 | 1 | 2 => vec!["f-sky".to_string()],
                3 => vec!["f-bg".to_string()],
                4 => vec!["f-color".to_string(), "f-sky".to_string()],
                _ => vec![],
            };
            let tags: Vec<String> = if i % 3 == 0 { vec![] } else { vec![r.pick(&tag_pool).to_string(), r.pick(&tag_pool).to_string()] };
            let tags = {
                let mut t: Vec<String> = Vec::new();
                for x in tags {
                    if !t.contains(&x) {
                        t.push(x);
                    }
                }
                t
            };
            let pic = draw(&id, 64, 64);
            let (pal, pal_w) = palette(&image::DynamicImage::ImageRgba8(pic));
            items.push(Item {
                id: id.clone(),
                name: n.to_string(),
                mime: mime_for_ext(&ext).into(),
                ext,
                size: (w as u64 * h as u64 * 3) / (6 + (i as u64 % 5)),
                width: w,
                height: h,
                tags,
                folders,
                annotation: String::new(),
                cite: None,
                url: if i % 4 == 0 { "https://example.com/gallery".into() } else { String::new() },
                star: [0, 0, 5, 0, 4, 0, 3][i % 7],
                palette: pal,
                palette_w: pal_w,
                added: base + i as i64 * 3_600_000 * 7,
                modified: base + i as i64 * 3_600_000 * 7,
                taken: 0,
                taken_off: None,
                deleted: i == names.len() - 1,
                has_thumb: true,
                fk: String::new(),
                clip: None,
                board: None,
                link: false,
                ch: String::new(),
                vault: None,
                members: vec![],
            });
        }
        Demo {
            lib: Library { rev: 1, name: tr("내 스크랩북").into(), folders, items, ..Default::default() },
            uploads: HashMap::new(),
            next: 0,
        }
    }

    fn changed(&mut self) {
        self.lib.rev += 1;
    }
}

pub fn run(d: &Arc<Mutex<Demo>>, job: Job, send: &dyn Fn(Reply)) {
    // Thumbnails are drawn outside the lock (it can take a moment).
    if let Job::Thumb(id) | Job::Original(id) = &job {
        let up = d.lock().unwrap_or_else(|e| e.into_inner()).uploads.get(id).cloned();
        let original = matches!(job, Job::Original(_));
        let img = match up {
            Some(i) => Ok(i),
            None => {
                let (w, h) = d
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .lib
                    .item(id)
                    .map(|i| (i.width.max(1), i.height.max(1)))
                    .unwrap_or((400, 300));
                let max = if original { 1600.0 } else { 480.0 };
                let k = (max / w.max(h) as f32).min(1.0);
                let (tw, th) = (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1));
                Ok(to_color_image(&draw(id, tw, th)))
            }
        };
        send(if original { Reply::Original(id.clone(), img) } else { Reply::Thumb(id.clone(), img) });
        return;
    }
    let mut g = d.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_ms();
    match job {
        Job::Library => send(Reply::Library(Ok(g.lib.clone()))),
        Job::Rev => send(Reply::Rev(Ok(g.lib.rev))),
        Job::Patch(id, p) => {
            if let Some(it) = g.lib.items.iter_mut().find(|i| i.id == id) {
                if let Some(n) = p.name.filter(|n| !n.trim().is_empty()) {
                    it.name = n.trim().into();
                }
                if let Some(t) = p.tags {
                    it.tags = t.iter().map(|x| clean_tag(x)).filter(|x| !x.is_empty()).collect();
                    it.tags.dedup();
                }
                if let Some(f) = p.folders {
                    it.folders = f;
                }
                if let Some(a) = p.annotation {
                    it.annotation = a;
                }
                if let Some(u) = p.url {
                    it.url = u;
                }
                if let Some(s) = p.star {
                    it.star = s.min(5);
                }
                it.modified = now;
            }
            g.changed();
            send(Reply::Changed(Ok(String::new())));
        }
        Job::Batch(b, msg) => {
            let ids: Vec<String> = b.ids.clone();
            if b.action == "delete" {
                g.lib.items.retain(|i| !ids.contains(&i.id));
            } else {
                for it in g.lib.items.iter_mut().filter(|i| ids.contains(&i.id)) {
                    match b.action.as_str() {
                        "trash" => it.deleted = true,
                        "restore" => it.deleted = false,
                        "add_tags" => {
                            for t in &b.tags {
                                let t = clean_tag(t);
                                if !t.is_empty() && !it.tags.contains(&t) {
                                    it.tags.push(t);
                                }
                            }
                        }
                        "remove_tags" => it.tags.retain(|t| !b.tags.contains(t)),
                        "add_folder" => {
                            if let Some(f) = &b.folder {
                                if !it.folders.contains(f) {
                                    it.folders.push(f.clone());
                                }
                            }
                        }
                        "remove_folder" => {
                            if let Some(f) = &b.folder {
                                it.folders.retain(|x| x != f);
                            }
                        }
                        "move_folder" => it.folders = b.folder.iter().cloned().collect(),
                        _ => {}
                    }
                    it.modified = now;
                }
            }
            g.changed();
            send(Reply::Changed(Ok(msg)));
        }
        Job::CreateFolder(name, parent) => {
            g.next += 1;
            let f = Folder { id: format!("fnew{}", g.next), name, parent, color: String::new(), created: now, lock: None };
            g.lib.folders.push(f.clone());
            g.changed();
            send(Reply::FolderCreated(Ok(f)));
        }
        Job::UpdateFolder(id, r) => {
            if let Some(f) = g.lib.folders.iter_mut().find(|f| f.id == id) {
                if let Some(n) = r.name {
                    f.name = n;
                }
                if let Some(p) = r.parent {
                    f.parent = p;
                }
            }
            g.changed();
            send(Reply::Changed(Ok(String::new())));
        }
        Job::DeleteFolder(id) => {
            let parent = g.lib.folder(&id).and_then(|f| f.parent.clone());
            for f in g.lib.folders.iter_mut() {
                if f.parent.as_deref() == Some(id.as_str()) {
                    f.parent = parent.clone();
                }
            }
            g.lib.folders.retain(|f| f.id != id);
            for it in g.lib.items.iter_mut() {
                it.folders.retain(|f| *f != id);
            }
            g.changed();
            send(Reply::Changed(Ok(tr("폴더를 삭제했습니다").into())));
        }
        Job::EmptyTrash => {
            g.lib.items.retain(|i| !i.deleted);
            g.changed();
            send(Reply::Changed(Ok(tr("휴지통을 비웠습니다").into())));
        }
        Job::RenameLibrary(n) => {
            g.lib.name = n;
            g.changed();
            send(Reply::Changed(Ok(String::new())));
        }
        Job::Upload(paths, folder) => {
            let (mut n, mut ids) = (0, Vec::new());
            for p in paths {
                let Ok(bytes) = std::fs::read(&p) else { continue };
                g.next += 1;
                let id = format!("up{}", g.next);
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let (stem, ext) = name.rsplit_once('.').map(|(a, b)| (a.to_string(), b.to_ascii_lowercase())).unwrap_or((name.clone(), String::new()));
                let mut it = Item {
                    id: id.clone(),
                    name: stem,
                    mime: mime_for_ext(&ext).into(),
                    ext,
                    size: bytes.len() as u64,
                    folders: folder.iter().cloned().collect(),
                    added: now,
                    modified: now,
                    ..Default::default()
                };
                if let Ok(img) = crate::backend::decode_image(&bytes, 1600) {
                    if let Ok(full) = image::load_from_memory(&bytes) {
                        it.width = full.width();
                        it.height = full.height();
                        (it.palette, it.palette_w) = palette(&full);
                    }
                    it.has_thumb = true;
                    g.uploads.insert(id.clone(), img);
                }
                g.lib.items.push(it);
                ids.push(id);
                n += 1;
            }
            g.changed();
            send(Reply::Added(ids));
            send(Reply::Changed(Ok(trf!("{0}개를 추가했습니다 (데모: 이 컴퓨터에만 임시 저장)", n))));
        }
        Job::Copy(items) => {
            drop(g);
            let dir = std::env::temp_dir().join("gleanash-demo-copy");
            let _ = std::fs::create_dir_all(&dir);
            let files: Vec<std::path::PathBuf> = items
                .iter()
                .filter(|it| it.ext != "url")
                .filter_map(|it| {
                    let p = dir.join(safe_name(&format!("{}.png", it.name)));
                    draw(&it.id, it.width.clamp(1, 1600), it.height.clamp(1, 1600)).save(&p).ok().map(|_| p)
                })
                .collect();
            let image = if files.len() == 1 { files.first().cloned() } else { None };
            send(Reply::Changed(crate::clip::write(&files, image.as_deref(), None).map(|_| trf!("{0}개를 복사했습니다", files.len()))));
        }
        Job::PasteImage(w, h, rgba, _, folder) => {
            drop(g);
            let path = std::env::temp_dir().join(safe_name(&crate::clip::pasted_name()));
            match crate::clip::png(w, h, rgba).and_then(|b| std::fs::write(&path, b).map_err(|e| e.to_string())) {
                Ok(()) => run(d, Job::Upload(vec![path], folder), send),
                Err(e) => send(Reply::Changed(Err(e))),
            }
        }
        Job::WebDrop { files, folder, .. } => {
            drop(g);
            let paths: Vec<std::path::PathBuf> = files
                .into_iter()
                .filter_map(|(name, bytes)| {
                    let p = std::env::temp_dir().join(safe_name(&name));
                    std::fs::write(&p, bytes).ok().map(|_| p)
                })
                .collect();
            run(d, Job::Upload(paths, folder), send);
        }
        Job::ImportUrl(_, _) => send(Reply::Changed(Err(tr("데모 스크랩북에서는 주소 가져오기를 쓸 수 없습니다").into()))),
        Job::RefindPdf(_) => send(Reply::Changed(Err(tr("PDF를 찾지 못했습니다").into()))),
        Job::Export(items, dir) => {
            let mut n = 0;
            drop(g);
            for it in items {
                let img = draw(&it.id, it.width.clamp(1, 1600), it.height.clamp(1, 1600));
                let path = crate::backend::unique_path(&dir, &format!("{}.png", it.name));
                if img.save(&path).is_ok() {
                    n += 1;
                }
            }
            send(Reply::Changed(Ok(trf!("{0}개를 내보냈습니다", n))));
        }
        Job::OpenOriginal(it) => {
            drop(g);
            if it.ext == "url" {
                if let Err(e) = crate::backend::open_web(&it.url) {
                    send(Reply::Changed(Err(e)));
                }
                return;
            }
            let path = std::env::temp_dir().join(format!("gleanash-demo-{}.png", it.id));
            if draw(&it.id, it.width.clamp(1, 1600), it.height.clamp(1, 1600)).save(&path).is_ok() {
                crate::backend::open_path(&path.to_string_lossy());
            }
        }
        Job::LockFolder(..) | Job::UnlockFolder(..) | Job::Relock(_) | Job::RemoveLock(_) | Job::OpenOldKey(..) | Job::ChangePassword(..) | Job::RenameDevice(_) | Job::CompareAgain | Job::Tidy(_) => {
            send(Reply::Changed(Err(tr("데모 스크랩북에서는 비밀번호와 암호화 기능을 쓸 수 없습니다").into())))
        }
        Job::Thumb(_) | Job::Original(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{palette, palette_weights, safe_file_name, safe_name};

    /// The shares of a sample, shared with `web/tests/tauri_adapter.mjs` (1-core.js `paletteWeights`).
    #[test]
    fn palette_weights_vectors() {
        let v: serde_json::Value = serde_json::from_str(include_str!("../web/tests/fixtures/color_vectors.json")).unwrap();
        let cases = v["shares"].as_array().unwrap();
        assert!(cases.len() >= 5);
        for c in cases {
            let colours: Vec<[u8; 3]> = serde_json::from_value(c["palette"].clone()).unwrap();
            let runs: Vec<[u32; 5]> = serde_json::from_value(c["px"].clone()).unwrap();
            let px = runs.iter().flat_map(|r| std::iter::repeat([r[0] as u8, r[1] as u8, r[2] as u8, r[3] as u8]).take(r[4] as usize));
            let want: Vec<u8> = serde_json::from_value(c["weights"].clone()).unwrap();
            assert_eq!(palette_weights(px, &colours), want, "{c}");
        }
    }

    /// A picture's colours come with their shares.
    #[test]
    fn palette_of_a_picture() {
        let img = image::RgbaImage::from_fn(96, 96, |x, _| image::Rgba(if x < 72 { [200, 10, 10, 255] } else { [10, 10, 200, 255] }));
        assert_eq!(palette(&image::DynamicImage::ImageRgba8(img)), (vec![[200, 10, 10], [10, 10, 200]], vec![75, 25]));
    }

    /// Item names come from any device of the library: never a path, a
    /// device name or an overlong name on this computer.
    #[test]
    fn file_names_from_item_names_are_safe() {
        assert_eq!(safe_name(r"..\..\Windows\evil.exe"), "_.._Windows_evil.exe");
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_name(r"C:\x.jpg"), "C__x.jpg");
        assert_eq!(safe_name("..."), "file");
        assert_eq!(safe_name("CON.jpg"), "_CON.jpg");
        assert_eq!(safe_name("nul"), "_nul");
        assert_eq!(safe_name("com7.png"), "_com7.png");
        assert_eq!(safe_name("console.png"), "console.png");
        for n in ["CONIN$", "conout$.txt", "COM¹", "com².jpg", "LPT³.png", "lpt0"] {
            assert_eq!(safe_name(n), format!("_{n}"));
        }
        for n in ["CONIN", "COM10", "COM⁴", "LPT", "COM¹x.png"] {
            assert_eq!(safe_name(n), n);
        }
        // Format characters (Cf): the bidirectional ones, zero width ones, tags.
        assert_eq!(safe_name("photo\u{202e}gpj.exe"), "photogpj.exe");
        assert_eq!(safe_name("\u{feff}a\u{200b}b\u{2066}c\u{e0041}.\u{200f}png"), "abc.png");
        assert_eq!(safe_name("\u{202e}\u{200d}"), "file");
        assert_eq!(safe_name("C\u{ad}ON"), "_CON");
        // No dot or space is left at the end, where Windows would drop it.
        assert_eq!(safe_name("a.lnk . "), "a.lnk");
        assert_eq!(safe_name(&"a ".repeat(100)), "a ".repeat(60).trim_end());
        let long = format!("{}.jpeg", "가".repeat(300));
        let s = safe_name(&long);
        assert!(s.chars().count() <= 120 && s.ends_with(".jpeg"), "{s}");
        assert_eq!(safe_name("노을.png"), "노을.png");
        for n in ["a.lnk", "a.URL", "a.scf", "a.library-ms", "a.search-ms", "a.searchConnector-ms", "a.theme"] {
            assert_eq!(safe_file_name(n), format!("{n}.txt"));
        }
        assert_eq!(safe_file_name("a.lnk. \u{200b}"), "a.lnk.txt");
        for n in ["a.png", "lnk", "a.lnk.png", "url"] {
            assert_eq!(safe_file_name(n), n);
        }
    }
}

/// The same sample library as a real one (`control`'s `demo` command: the
/// Tauri shell has no in-memory backend): its folders, then each picture drawn
/// (at most 900 px on the long side) and added as a file, with its tags,
/// rating, address and folders; the last one in the trash. The folder with a
/// password is left out (its password could not be told). Returns the items made.
pub fn fill_session(s: &crate::session::Session) -> Result<usize, String> {
    let d = Demo::new();
    let mut ids: HashMap<String, String> = HashMap::new();
    for f in d.lib.folders.iter().filter(|f| f.lock.is_none()) {
        let parent = f.parent.as_ref().and_then(|p| ids.get(p)).cloned();
        let made = s.create_folder(&f.name, parent.as_deref())?;
        ids.insert(f.id.clone(), made.id);
    }
    let mut n = 0;
    for it in &d.lib.items {
        let k = 900.0 / it.width.max(it.height).max(1) as f32;
        let (w, h) = (((it.width as f32 * k).round() as u32).max(16), ((it.height as f32 * k).round() as u32).max(16));
        let pic = image::DynamicImage::ImageRgba8(draw(&it.id, w, h));
        let mut bytes = Vec::new();
        let ext = if it.ext == "jpg" { "jpg" } else { "png" };
        let fmt = if ext == "jpg" { image::ImageFormat::Jpeg } else { image::ImageFormat::Png };
        let pic = if ext == "jpg" { image::DynamicImage::ImageRgb8(pic.to_rgb8()) } else { pic };
        pic.write_to(&mut std::io::Cursor::new(&mut bytes), fmt).map_err(|e| e.to_string())?;
        let made = s.add_file(&bytes, &format!("{}.{ext}", safe_name(&it.name)), None, &it.url)?;
        let edit = crate::session::ItemEdit {
            star: (it.star > 0).then_some(it.star),
            add_tags: it.tags.clone(),
            add_folders: it.folders.iter().filter_map(|f| ids.get(f).cloned()).collect(),
            trash: it.deleted.then_some(true),
            ..Default::default()
        };
        s.edit(&[made.id.clone()], &edit)?;
        n += 1;
    }
    Ok(n)
}
