//! Interface languages: Korean (the source text), English, Japanese and
//! Simplified Chinese.
//!
//! Every text in the code is written in Korean and wrapped: `tr("폴더")`, or
//! `trf!("{0}개를 추가했습니다", n)` when it has values in it. The
//! translations live in `i18n/strings.json`, shared with the web app (the
//! server builds the same file into it), keyed by the Korean text.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Ko,
    En,
    Ja,
    Zh,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::Ko, Lang::En, Lang::Ja, Lang::Zh];

    pub fn code(self) -> &'static str {
        match self {
            Lang::Ko => "ko",
            Lang::En => "en",
            Lang::Ja => "ja",
            Lang::Zh => "zh",
        }
    }

    /// "ko", "ko-KR", "ja_JP", "zh-Hans-CN", "en-US"… (other languages: None).
    pub fn from_code(s: &str) -> Option<Lang> {
        let s = s.trim().to_ascii_lowercase();
        let base = s.split(['-', '_', '.']).next().unwrap_or("");
        Some(match base {
            "ko" => Lang::Ko,
            "en" => Lang::En,
            "ja" => Lang::Ja,
            "zh" => Lang::Zh,
            _ => return None,
        })
    }

    /// The language's own name, for the language menu.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Ko => "한국어",
            Lang::En => "English",
            Lang::Ja => "日本語",
            Lang::Zh => "简体中文",
        }
    }

    fn column(self) -> Option<usize> {
        match self {
            Lang::Ko => None,
            Lang::En => Some(0),
            Lang::Ja => Some(1),
            Lang::Zh => Some(2),
        }
    }
}

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn lang() -> Lang {
    Lang::ALL[LANG.load(Ordering::Relaxed) as usize % 4]
}

pub fn set_lang(l: Lang) {
    LANG.store(Lang::ALL.iter().position(|x| *x == l).unwrap_or(0) as u8, Ordering::Relaxed);
}

/// The computer's language; languages without a translation get English.
pub fn system_lang() -> Lang {
    sys_locale::get_locales().find_map(|l| Lang::from_code(&l)).unwrap_or(Lang::En)
}

const CATALOG: &str = include_str!("../i18n/strings.json");

/// Korean text → [English, Japanese, Chinese].
fn table() -> &'static HashMap<String, [String; 3]> {
    static T: OnceLock<HashMap<String, [String; 3]>> = OnceLock::new();
    T.get_or_init(|| {
        let raw: HashMap<String, HashMap<String, String>> = serde_json::from_str(CATALOG).unwrap_or_default();
        raw.into_iter()
            .map(|(k, v)| {
                let get = |c: &str| v.get(c).cloned().unwrap_or_default();
                (k, [get("en"), get("ja"), get("zh")])
            })
            .collect()
    })
}

/// The text in the current language (English, then Korean, when a translation is missing).
pub fn tr(ko: &'static str) -> &'static str {
    let Some(col) = lang().column() else { return ko };
    match table().get(ko) {
        Some(row) if !row[col].is_empty() => &row[col],
        Some(row) if !row[0].is_empty() => &row[0],
        _ => ko,
    }
}

/// Put values into `{0}`, `{1}`… of a translated text.
pub fn fill(text: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('}').and_then(|j| after[..j].parse::<usize>().ok().map(|n| (j, n))) {
            Some((j, n)) if n < args.len() => {
                out.push_str(&args[n].to_string());
                rest = &after[j + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `trf!("{0}개를 추가했습니다", n)`: a translated text with values in it.
#[macro_export]
macro_rules! trf {
    ($k:literal $(, $a:expr)* $(,)?) => {
        $crate::i18n::fill($crate::i18n::tr($k), &[$(&$a as &dyn std::fmt::Display),*])
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = s;
        while let Some(i) = rest.find('{') {
            let after = &rest[i + 1..];
            if let Some(j) = after.find('}') {
                if after[..j].parse::<usize>().is_ok() {
                    out.insert(after[..j].to_string());
                }
                rest = &after[j + 1..];
            } else {
                break;
            }
        }
        out
    }

    /// Texts wrapped in `tr("…")` / `trf!("…"` (desktop) or `t("…"` (web app).
    fn used_keys(dir: &std::path::Path, ext: &str, calls: &[&str]) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()) {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some(ext) {
                continue;
            }
            let src = std::fs::read_to_string(&p).unwrap();
            let src = src.split("#[cfg(test)]").next().unwrap_or("");
            for call in calls {
                for (pos, _) in src.match_indices(call) {
                    if pos > 0 && src[..pos].chars().last().map(|c| c.is_alphanumeric() || c == '_' || c == '.').unwrap_or(false) {
                        continue; // e.g. `attr(` or `x.t(`
                    }
                    let lit = &src[pos + call.len()..];
                    let mut s = String::new();
                    let mut chars = lit.chars();
                    while let Some(c) = chars.next() {
                        match c {
                            '\\' => match chars.next() {
                                Some('n') => s.push('\n'),
                                Some('t') => s.push('\t'),
                                Some(o) => s.push(o),
                                None => break,
                            },
                            '"' => break,
                            _ => s.push(c),
                        }
                    }
                    out.push((s, format!("{}", p.file_name().unwrap().to_string_lossy())));
                }
            }
        }
        out
    }

    #[test]
    fn every_text_is_translated_with_the_same_values() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut keys = used_keys(&root.join("src"), "rs", &["tr(\"", "trf!(\""]);
        // The shells' own texts (the desktop's tray and WebView2 message box, the iPhone app's).
        for shell in ["desktop-tauri/src", "mobile-tauri/src"] {
            keys.extend(used_keys(&root.join(shell), "rs", &["tr(\"", "trf!(\""]));
        }
        keys.extend(used_keys(&root.join("web/js"), "js", &["t(\""]));
        assert!(keys.len() > 300, "found only {} texts", keys.len());
        let mut missing = Vec::new();
        for (k, file) in &keys {
            match table().get(k) {
                None => missing.push(format!("{file}: \"{k}\" has no translations")),
                Some(row) => {
                    for (lang, text) in ["en", "ja", "zh"].iter().zip(row) {
                        if text.trim().is_empty() {
                            missing.push(format!("{file}: \"{k}\" has no {lang}"));
                        } else if placeholders(text) != placeholders(k) {
                            missing.push(format!("{file}: \"{k}\" — {lang} \"{text}\" has other {{n}} values"));
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{} problems:\n{}", missing.len(), missing.join("\n"));
    }

    /// The device roles are no longer chosen on screen, and what a device
    /// that keeps every original is called is "보관 기기" / "Archive" / 保管デバイス / 归档设备 (not "저장소" / "Storage").
    /// These are the texts that were removed or replaced; none may come back, and no source may still call them.
    const RETIRED: &[&str] = &[
        "저장소",
        "이 라이브러리를 가진 기기들입니다. '저장소' 기기는 원본을 모두 가지고 있습니다.",
        "필요한 것만",
        "새 기기에서 Gleanash를 열고 '다른 기기에서 연결하기'를 고른 뒤 이 코드를 넣거나 QR 코드를 찍으세요. 그 기기에서 라이브러리 비밀번호와 역할(필요한 것만 / 저장소)도 고릅니다.",
        "다른 '보관' 기기가 없어 원본은 이 컴퓨터에만 보관됩니다",
        "이 기기의 역할",
        "저장소로 만들기",
        "필요한 것만 동기화",
        "이 브라우저 탭은 저장소가 될 수 없습니다",
        "저장소는 라이브러리의 원본을 모두 받아 둡니다. 저장 공간이 모자라면 브라우저가 받기를 멈춥니다.",
        "원본은 저장소 '{0}'에만 있습니다. 그 컴퓨터를 잃으면 원본도 잃습니다.",
        "이 기기를 저장소로",
        "저장소가 하나뿐입니다",
        "다른 기기를 저장소로 만들거나, 그 컴퓨터에서 백업을 설정하세요.",
        "아직 이 폰에만 있는 것 {0}개. 저장소 PC를 켜 두고 이 화면을 열어 두세요.",
        "아직 다른 기기와 연결되지 않아 알 수 없습니다. 저장소 PC를 켜 두고 이 화면을 열어 두세요.",
        "저장소에 오래 연결되지 않았습니다",
        "저장소 '{0}'에 {1}일 동안 연결되지 않았습니다. 그 저장소만 확인한 원본은 이 기기에서 지우지 않고 남겨 둡니다.",
        "이 기기를 어떻게 쓸까요?",
        "평소에는 저용량 미리보기만 받습니다. 사진을 열 때 원본을 저장소 기기에서 가져옵니다.",
        "라이브러리의 모든 원본을 이 기기에 받아 둡니다. 다른 기기에서 원본을 가져갈 수 있습니다.",
        "이 기기에 추천",
        "설정 → 기기에서 언제든지 바꿀 수 있습니다.",
        "미리보기만 받고, 원본은 열 때 저장소에서 가져옵니다.",
        "모든 원본을 이 기기에 받아 둡니다.",
        "저장소로 만들까요?",
        "라이브러리의 모든 원본을 이 기기에 받기 시작합니다. 지금 남은 공간: {0}. 공간이 모자라면 받기를 멈춥니다.",
        "저장소로 설정했습니다. 원본을 받기 시작합니다.",
        "이제 필요한 것만 동기화합니다. 다른 저장소가 확인한 원본은 공간을 위해 정리될 수 있습니다.",
        "Gleanash 라이브러리",
        "'추가'를 누르고, 홈 화면의 Gleanash 아이콘으로 엽니다",
        "'추가'를 누르고, Dock의 Gleanash로 엽니다",
        "새 폰에서 Gleanash를 열고 '다른 기기에서 연결하기'로 이 코드를 넣습니다.",
        "Gleanash로 돌아옵니다. PC가 온라인이면 직접 연결을 확인합니다.",
    ];

    #[test]
    fn retired_role_texts_are_gone() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for k in RETIRED {
            assert!(!table().contains_key(*k), "retired text is back in strings.json: {k}");
        }
        let mut sources = String::new();
        for (dir, ext) in [("src", "rs"), ("web/js", "js")] {
            for e in std::fs::read_dir(root.join(dir)).unwrap().filter_map(|e| e.ok()) {
                if e.path().extension().and_then(|x| x.to_str()) == Some(ext) {
                    let text = std::fs::read_to_string(e.path()).unwrap();
                    // The retired texts are listed in this very test module, so leave test modules out.
                    sources.push_str(text.split("#[cfg(test)]").next().unwrap_or(""));
                }
            }
        }
        for k in RETIRED {
            assert!(!sources.contains(&format!("\"{k}\"")), "a source still names the retired text: {k}");
        }
    }

    #[test]
    fn no_text_uses_the_old_role_words() {
        for (ko, [en, ja, zh]) in table() {
            // ko: the role is 보관 기기; 저장 공간 / 저장 위치 (room, place) stay.
            assert!(!ko.contains("저장소"), "ko still says 저장소: {ko}");
            assert!(!ko.contains("필요한 것만"), "ko still says 필요한 것만: {ko}");
            // en: "Storage" / "storage device" meant the role; "out of storage space" is room and stays.
            let low = en.to_lowercase();
            assert!(!en.contains("Storage") && !low.contains("storage device") && !low.contains("a storage") && !low.contains("the storage") && !low.contains("another storage"), "en still says Storage for the role: {en}");
            assert!(!ja.contains("ストレージ"), "ja: {ja}");
            assert!(!zh.contains("存储设备") && !zh.contains("存储电脑") && !zh.contains("存档设备"), "zh still says 存储设备/存档设备 for the archive (it is 归档设备): {zh}");
        }
    }

    /// What the user keeps is a scrapbook (ko 스크랩북, en scrapbook, ja スクラップブック, zh 剪贴簿), not a
    /// library. Only Eagle's own library (the thing imported from Eagle) keeps its name.
    #[test]
    fn the_collection_is_a_scrapbook() {
        let strip = |s: &str, eagle: &[&str]| eagle.iter().fold(s.to_string(), |acc, e| acc.replace(e, ""));
        for (ko, [en, ja, zh]) in table() {
            let ko_rest = strip(ko, &["Eagle 라이브러리"]);
            assert!(!ko_rest.contains("라이브러리"), "ko says 라이브러리, the word is 스크랩북: {ko}");
            let en_rest = strip(&en.to_lowercase(), &["eagle library", ".library"]);
            assert!(!en_rest.contains("library") && !en_rest.contains("libraries"), "en says library, the word is scrapbook: {en}");
            let ja_rest = strip(ja, &["Eagle ライブラリ", "Eagle のライブラリ"]);
            assert!(!ja_rest.contains("ライブラリ"), "ja says ライブラリ, the word is スクラップブック: {ja}");
            assert!(!zh.contains("资料库") && !strip(zh, &["Eagle 资源库"]).contains("资源库"), "zh says 资料库, the word is 剪贴簿: {zh}");
        }
    }

    /// One word per thing in every language, so a hint can name a button by its own label.
    /// ja: デバイス (not 端末); ko: 별점 (not 평가) and 메모 (not 설명) for the note; zh: 连接码 (not 连接代码).
    #[test]
    fn one_word_per_thing() {
        for (ko, [en, ja, zh]) in table() {
            assert!(!ja.contains("端末"), "ja says 端末, the word is デバイス: {ja}");
            assert!(!zh.contains("连接代码"), "zh says 连接代码, the word is 连接码: {zh}");
            assert!(!ko.contains("평가"), "ko says 평가, the word for the rating is 별점: {ko}");
            assert!(ko != "설명" && !ko.contains("태그·폴더·설명"), "ko calls the note 설명, it is 메모: {ko}");
            // "Add device" is the button: any ja text that names it uses its label.
            if en.contains("Add device") {
                assert!(ja.contains("デバイスを追加"), "ja does not name the 'Add device' button by its label: {ja}");
            }
        }
    }

    #[test]
    fn fills_values_in_any_order() {
        assert_eq!(fill("{1} of {0}", &[&3, &"x"]), "x of 3");
        assert_eq!(fill("{0}개 {9} {x} {", &[&2]), "2개 {9} {x} {");
    }

    #[test]
    fn language_codes() {
        assert_eq!(Lang::from_code("ko-KR"), Some(Lang::Ko));
        assert_eq!(Lang::from_code("zh-Hans-CN"), Some(Lang::Zh));
        assert_eq!(Lang::from_code("ja_JP.UTF-8"), Some(Lang::Ja));
        assert_eq!(Lang::from_code("fr-FR"), None);
    }
}
