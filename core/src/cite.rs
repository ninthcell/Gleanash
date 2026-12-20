//! Paper metadata of an item: the `cite` field.
//!
//! A paper link or a paper PDF carries what a citation resolver found:
//! title, authors, where and when it was published, its identifiers and its
//! abstract. The field is an item field with its own stamp (not part of the
//! file group): it describes the paper the item is about, and may later be
//! edited like the item's name.
//!
//! [`Cite::tidy`] enforces the limits and formats in one place, both before a
//! write and in [`Cite::shown`] for values that arrived from another device.

use serde::{Deserialize, Serialize};

/// The limits of one [`Cite`], in characters.
pub const TITLE_MAX: usize = 500;
pub const NAME_PART_MAX: usize = 200;
pub const ABSTRACT_MAX: usize = 3_000;
pub const OTHER_MAX: usize = 300;
pub const AUTHOR_MAX: usize = 100;

/// CSL item types this version keeps; anything else becomes `article`.
const TYPES: [&str; 7] = ["article-journal", "paper-conference", "article", "report", "thesis", "book", "chapter"];
/// Where the metadata came from.
const SOURCES: [&str; 4] = ["doi", "page", "arxiv", "pdf"];

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// One author: a person (`family` and `given`) or an organization
/// (`literal`). Empty parts are left out of the JSON.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Name {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub family: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub given: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub literal: String,
}

/// The paper metadata of an item (CSL-like, a small fixed subset).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cite {
    /// CSL type: `article-journal`, `paper-conference`, `article`, `report`,
    /// `thesis`, `book` or `chapter`; anything else is `article`.
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub r#type: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// At most [`AUTHOR_MAX`] authors; the rest are counted in `more`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub author: Vec<Name>,
    /// How many authors were left out after the first [`AUTHOR_MAX`].
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub more: u32,
    /// `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub issued: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub container: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub volume: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub issue: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub page: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub publisher: String,
    /// Lower-case DOI starting with `10.`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub doi: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub arxiv: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pmcid: String,
    #[serde(rename = "abstract", skip_serializing_if = "String::is_empty")]
    pub r#abstract: String,
    /// The address the PDF was fetched from (`http(s)` only).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pdf: String,
    /// `doi`, `page`, `arxiv` or `pdf`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub src: String,
}

/// Clean one piece of text: control characters are dropped, every run of
/// whitespace becomes one space, the ends are trimmed, and the result is at
/// most `limit` characters.
fn clean(s: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut n = 0;
    let mut space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            space = !out.is_empty();
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if space {
            if n >= limit {
                break;
            }
            out.push(' ');
            n += 1;
            space = false;
        }
        if n >= limit {
            break;
        }
        out.push(ch);
        n += 1;
    }
    out.trim_end().to_string()
}

fn truncate_chars(s: &mut String, limit: usize) {
    if s.chars().count() > limit {
        let cut = s.char_indices().nth(limit).map_or(s.len(), |(i, _)| i);
        s.truncate(cut);
    }
}

fn valid_issued(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |from: usize, to: usize| b[from..to].iter().all(u8::is_ascii_digit);
    let number = |from: usize, to: usize| s[from..to].parse::<u32>().unwrap_or(0);
    match b.len() {
        4 => digits(0, 4),
        7 => digits(0, 4) && b[4] == b'-' && digits(5, 7) && (1..=12).contains(&number(5, 7)),
        10 => {
            digits(0, 4)
                && b[4] == b'-'
                && digits(5, 7)
                && (1..=12).contains(&number(5, 7))
                && b[7] == b'-'
                && digits(8, 10)
                && (1..=31).contains(&number(8, 10))
        }
        _ => false,
    }
}

fn valid_doi(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("10.") else { return false };
    let Some((prefix, suffix)) = rest.split_once('/') else { return false };
    (4..=9).contains(&prefix.len())
        && prefix.bytes().all(|b| b.is_ascii_digit())
        && !suffix.is_empty()
        && !suffix.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '<' | '>'))
}

fn valid_pdf(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    let scheme = if lower.starts_with("https://") {
        8
    } else if lower.starts_with("http://") {
        7
    } else {
        return false;
    };
    let rest = &s[scheme..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    !authority.is_empty() && !authority.contains('@') && !rest.chars().any(char::is_whitespace)
}

impl Name {
    fn tidy(&mut self) {
        self.family = clean(&self.family, NAME_PART_MAX);
        self.given = clean(&self.given, NAME_PART_MAX);
        self.literal = clean(&self.literal, NAME_PART_MAX);
        if !self.literal.is_empty() {
            self.family.clear();
            self.given.clear();
        }
    }

    fn is_empty(&self) -> bool {
        self.family.is_empty() && self.given.is_empty() && self.literal.is_empty()
    }
}

impl Cite {
    /// Enforce the limits and formats: clean every string, keep at most
    /// [`AUTHOR_MAX`] authors (counting the rest in `more`), clear an invalid
    /// `issued`, `doi` or `pdf`, and make an unknown `type` `article`.
    pub fn tidy(&mut self) {
        self.r#type = clean(&self.r#type, OTHER_MAX).to_ascii_lowercase();
        if !TYPES.contains(&self.r#type.as_str()) {
            self.r#type = "article".into();
        }
        self.title = clean(&self.title, TITLE_MAX);
        self.r#abstract = clean(&self.r#abstract, ABSTRACT_MAX);
        self.container = clean(&self.container, OTHER_MAX);
        self.volume = clean(&self.volume, OTHER_MAX);
        self.issue = clean(&self.issue, OTHER_MAX);
        self.page = clean(&self.page, OTHER_MAX);
        self.publisher = clean(&self.publisher, OTHER_MAX);
        self.arxiv = clean(&self.arxiv, OTHER_MAX);
        self.pmcid = clean(&self.pmcid, OTHER_MAX);

        self.author.iter_mut().for_each(Name::tidy);
        self.author.retain(|a| !a.is_empty());
        if self.author.len() > AUTHOR_MAX {
            let cut = self.author.len() - AUTHOR_MAX;
            self.author.truncate(AUTHOR_MAX);
            self.more = self.more.saturating_add(cut as u32);
        }

        self.issued = clean(&self.issued, OTHER_MAX);
        if !valid_issued(&self.issued) {
            self.issued.clear();
        }
        self.doi = clean(&self.doi, OTHER_MAX).to_lowercase();
        truncate_chars(&mut self.doi, OTHER_MAX);
        if !valid_doi(&self.doi) {
            self.doi.clear();
        }
        self.pdf = clean(&self.pdf, OTHER_MAX);
        if !valid_pdf(&self.pdf) {
            self.pdf.clear();
        }
        self.src = clean(&self.src, OTHER_MAX).to_ascii_lowercase();
        if !SOURCES.contains(&self.src.as_str()) {
            self.src.clear();
        }
    }

    /// The metadata as the apps show it: the same rules as [`Self::tidy`] on
    /// a value that arrived from another device. The stored document is not
    /// changed (as with `FileInfo::shown`).
    pub fn shown(&self) -> Cite {
        let mut c = self.clone();
        c.tidy();
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(family: &str, given: &str) -> Name {
        Name { family: family.into(), given: given.into(), literal: String::new() }
    }

    #[test]
    fn tidy_cleans_text_and_limits() {
        let long = "가".repeat(TITLE_MAX + 20);
        let mut c = Cite {
            r#type: "Article-Journal".into(),
            title: format!("  A\t title\nwith\u{0007} controls \u{0000} {long}  "),
            author: (0..AUTHOR_MAX + 3).map(|i| name(&format!("F{i}{}", "x".repeat(NAME_PART_MAX + 5)), "G")).collect(),
            issued: " 2017-06-12 ".into(),
            container: "C".repeat(OTHER_MAX + 10),
            doi: "  10.1000/AbC  ".into(),
            arxiv: "1706.03762v7".into(),
            r#abstract: format!("line1\nline2\t{}", "b".repeat(ABSTRACT_MAX + 50)),
            pdf: " https://arxiv.org/pdf/1706.03762v7 ".into(),
            src: " DOI ".into(),
            ..Default::default()
        };
        c.tidy();
        assert_eq!(c.r#type, "article-journal", "type is lower-cased and kept");
        assert_eq!(c.title.chars().count(), TITLE_MAX);
        assert!(c.title.starts_with("A title with controls"), "{:?}", c.title);
        assert!(!c.title.chars().any(|x| x.is_control()));
        assert_eq!(c.author.len(), AUTHOR_MAX);
        assert_eq!(c.more, 3, "the cut authors are counted");
        assert_eq!(c.author[0].family.chars().count(), NAME_PART_MAX);
        assert_eq!(c.issued, "2017-06-12");
        assert_eq!(c.container.chars().count(), OTHER_MAX);
        assert_eq!(c.doi, "10.1000/abc", "DOI is lower-cased");
        assert_eq!(c.arxiv, "1706.03762v7");
        assert_eq!(c.r#abstract.chars().count(), ABSTRACT_MAX);
        assert!(c.r#abstract.starts_with("line1 line2 "), "{:?}", &c.r#abstract[..20]);
        assert_eq!(c.pdf, "https://arxiv.org/pdf/1706.03762v7");
        assert_eq!(c.src, "doi");
    }

    #[test]
    fn tidy_checks_formats_and_type() {
        let mut c = Cite::default();
        c.tidy();
        assert_eq!(c.r#type, "article", "unknown or empty type becomes article");
        for (input, want) in [
            ("2020", "2020"),
            ("2020-12", "2020-12"),
            ("2020-12-31", "2020-12-31"),
            ("2020-13", ""),
            ("2020-00", ""),
            ("2020-1", ""),
            ("2020-12-32", ""),
            ("2020-12-00", ""),
            ("20", ""),
            ("2020-12-31T10:00", ""),
        ] {
            let mut c = Cite { issued: input.into(), ..Default::default() };
            c.tidy();
            assert_eq!(c.issued, want, "issued {input:?}");
        }
        for (input, want) in [("10.1234/abc", "10.1234/abc"), ("10.1234/", ""), ("11.1234/abc", ""), ("10.12/abc", ""), ("10.1234/a b", "")] {
            let mut c = Cite { doi: input.into(), ..Default::default() };
            c.tidy();
            assert_eq!(c.doi, want, "doi {input:?}");
        }
        for (input, want) in [
            ("https://example.com/a.pdf", "https://example.com/a.pdf"),
            ("http://example.com/a", "http://example.com/a"),
            ("ftp://example.com/a", ""),
            ("https://", ""),
            ("https://user@example.com/a.pdf", ""),
            ("https://example.com/a b", ""),
        ] {
            let mut c = Cite { pdf: input.into(), ..Default::default() };
            c.tidy();
            assert_eq!(c.pdf, want, "pdf {input:?}");
        }
        let mut c = Cite { src: "other".into(), r#type: "weird".into(), ..Default::default() };
        c.tidy();
        assert_eq!((c.src.as_str(), c.r#type.as_str()), ("", "article"));
    }

    #[test]
    fn literal_author_wins_and_empty_fields_are_left_out() {
        let mut n = Name { family: "Kim".into(), given: "M".into(), literal: "  OpenAI \n".into() };
        n.tidy();
        assert_eq!(n, Name { family: String::new(), given: String::new(), literal: "OpenAI".into() });
        let json = serde_json::to_string(&n).unwrap();
        assert_eq!(json, r#"{"literal":"OpenAI"}"#);
        let n = Name { family: "Kim".into(), given: "Mina".into(), literal: String::new() };
        assert_eq!(serde_json::to_string(&n).unwrap(), r#"{"family":"Kim","given":"Mina"}"#);

        let mut c = Cite {
            r#type: "paper-conference".into(),
            title: " A title ".into(),
            author: vec![name("Kim", ""), Name { literal: "OpenAI".into(), ..Default::default() }, Name::default()],
            issued: "2017".into(),
            ..Default::default()
        };
        c.tidy();
        assert_eq!(c.author.len(), 2, "an empty name is dropped");
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(json, r#"{"type":"paper-conference","title":"A title","author":[{"family":"Kim"},{"literal":"OpenAI"}],"issued":"2017"}"#);
        assert!(!json.contains("abstract") && !json.contains("doi") && !json.contains("more"));
    }

    #[test]
    fn shown_returns_the_filtered_copy() {
        let raw = Cite {
            r#type: "unknown".into(),
            title: "bad\u{0001}\ntitle".into(),
            r#abstract: "x".repeat(ABSTRACT_MAX + 1),
            doi: "10.1/bad".into(),
            pdf: "javascript:alert(1)".into(),
            ..Default::default()
        };
        let shown = raw.shown();
        assert_eq!(raw.title, "bad\u{0001}\ntitle", "the stored value is untouched");
        assert_eq!(shown.r#type, "article");
        assert_eq!(shown.title, "bad title");
        assert_eq!(shown.r#abstract.chars().count(), ABSTRACT_MAX);
        assert_eq!((shown.doi.as_str(), shown.pdf.as_str()), ("", ""));
    }
}
