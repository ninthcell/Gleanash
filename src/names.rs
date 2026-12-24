//! Names in the form a person types them. macOS takes the letters of a file's name apart ("é" is an "e" and an accent, "글"
//! its three jamo). Such a name looks the same, but typing it finds nothing, and a folder with it is not the folder that is
//! there already. So the names of files and folders are composed (NFC) where they come in. A scrapbook may have names from
//! before that, so a search, and an import that looks for the folder of a name, compare composed text on both sides. The
//! web app does the same (`composedName`, web/js/1-core.js).

use icu_normalizer::ComposingNormalizerBorrowed;
use std::borrow::Cow;

const NFC: ComposingNormalizerBorrowed<'static> = ComposingNormalizerBorrowed::new_nfc();

/// `text` composed, to compare.
pub(crate) fn nfc(text: &str) -> Cow<'_, str> {
    NFC.normalize(text)
}

/// The name of a file or folder, composed. The characters macOS leaves alone stay as they are: NFC would turn a CJK
/// compatibility ideograph (some Japanese names have one) into another character.
pub(crate) fn composed(name: &str) -> String {
    let kept = |c: char| matches!(c, '\u{2000}'..='\u{2FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{2F800}'..='\u{2FAFF}');
    name.split_inclusive(kept)
        .flat_map(|part| {
            let run = part.trim_end_matches(kept);
            [nfc(run), Cow::Borrowed(&part[run.len()..])]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_as_macos_writes_it_becomes_what_a_person_types() {
        for (disk, typed) in [
            ("\u{1109}\u{1173}\u{110F}\u{1173}\u{1105}\u{1175}\u{11AB}\u{1109}\u{1163}\u{11BA} 2026.png", "스크린샷 2026.png"),
            ("cafe\u{301}", "café"),
            ("\u{30AB}\u{3099}\u{30E9}\u{30B9}", "ガラス"),
            ("s\u{323}\u{307}", "\u{1E69}"),
        ] {
            assert_eq!(composed(disk), typed);
            assert_eq!(composed(typed), typed);
            assert_eq!(nfc(disk), typed);
        }
        for same in ["", "plain name.png", "사진 1", "Ünïcode", "\u{301}", "👩‍👩‍👧 family"] {
            assert_eq!(composed(same), same);
        }
    }

    #[test]
    fn what_macos_leaves_alone_stays() {
        for kept in ["\u{FA19}", "\u{212B}", "\u{2126}", "\u{2260}", "\u{2F81A}", "\u{FA19}\u{FA1B}"] {
            assert_eq!(composed(kept), kept);
        }
        assert_eq!(composed("\u{1100}\u{1161}\u{FA19}\u{1100}\u{1161} \u{212B}e\u{301}"), "가\u{FA19}가 \u{212B}é");
    }
}
