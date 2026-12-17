//! Splits a Decision Record into the Sections the Search Index holds. Every Section is
//! indexed under a header (the record's title and Concepts) and, once it has one, its
//! Context, so a Section still says which decision it belongs to when read alone.

use sha2::{Digest, Sha256};

use crate::store::AdrDoc;

/// The longest Section text, in characters; a longer part of a record is split on blank
/// lines (or, failing that, on whitespace) into several Sections.
pub(crate) const MAX_SECTION_CHARS: usize = 1500;

/// One searchable piece of a Decision Record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Section {
    /// Unique within the record and stable while the record's text is: `decision`,
    /// `decision#2`, ...
    pub key: String,
    /// What part of the record it is, as the record shows it: "Decisions taken", ...
    pub label: &'static str,
    pub text: String,
    /// Changes whenever the Section's header or text does.
    pub hash: String,
}

/// The parts of a record that are searched, in the order the record shows them.
fn parts(adr: &AdrDoc) -> [(&'static str, &'static str, String); 5] {
    let rules = adr
        .rules
        .iter()
        .map(|r| format!("- {}", r.trim()))
        .collect::<Vec<_>>()
        .join("\n");
    [
        ("summary", "Problem statement", adr.problem_statement.clone()),
        ("decision", "Decisions taken", adr.decisions_taken.clone()),
        ("alternatives", "Alternate decisions", adr.alternate_decisions.clone()),
        ("consequences", "Consequences", adr.consequences.clone()),
        ("rules", "Rules", rules),
    ]
}

/// The header every Section of `adr` is indexed under.
pub(crate) fn header(adr: &AdrDoc) -> String {
    if adr.concepts.is_empty() {
        adr.title.trim().to_owned()
    } else {
        format!("{}\nConcepts: {}", adr.title.trim(), adr.concepts.join(", "))
    }
}

/// The Sections of `adr`. A record with no text beyond its title still gets one, so its
/// title can be found.
pub(crate) fn sections(adr: &AdrDoc) -> Vec<Section> {
    let header = header(adr);
    let mut out = Vec::new();
    for (key, label, text) in parts(adr) {
        for (i, piece) in split(&text).into_iter().enumerate() {
            let key = if i == 0 { key.to_owned() } else { format!("{key}#{}", i + 1) };
            let hash = digest(&[&header, label, &piece]);
            out.push(Section { key, label, text: piece, hash });
        }
    }
    if out.is_empty() {
        out.push(Section {
            key: "summary".into(),
            label: "Problem statement",
            text: String::new(),
            hash: digest(&[&header, "Problem statement", ""]),
        });
    }
    out
}

/// What the index holds for a Section: its header, its Context if it has one, then its text.
pub(crate) fn indexed_text(header: &str, section: &Section, context: Option<&str>) -> String {
    let mut out = format!("{header}\n{}:", section.label);
    if let Some(context) = context.map(str::trim).filter(|c| !c.is_empty()) {
        out.push('\n');
        out.push_str(context);
    }
    if !section.text.is_empty() {
        out.push('\n');
        out.push_str(&section.text);
    }
    out
}

/// One hash for the whole record's searchable text: tells two versions of a record apart.
pub(crate) fn record_hash(adr: &AdrDoc, sections: &[Section]) -> String {
    let hashes: Vec<&str> = std::iter::once(adr.adr_id.as_str())
        .chain(sections.iter().map(|s| s.hash.as_str()))
        .collect();
    digest(&hashes)
}

fn digest(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        // A separator that cannot occur in text, so ("ab", "c") and ("a", "bc") differ.
        hasher.update([0u8]);
    }
    hasher
        .finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `text` in pieces of at most [`MAX_SECTION_CHARS`] characters, packed paragraph by
/// paragraph; none if it is blank.
fn split(text: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    for paragraph in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        for part in hard_split(paragraph) {
            let joined = current.chars().count() + 2 + part.chars().count();
            if !current.is_empty() && joined > MAX_SECTION_CHARS {
                pieces.push(std::mem::take(&mut current));
            }
            if !current.is_empty() {
                current.push_str("\n\n");
            }
            current.push_str(&part);
        }
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    pieces
}

/// A paragraph longer than [`MAX_SECTION_CHARS`] cut at whitespace into pieces that fit.
fn hard_split(paragraph: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    for word in paragraph.split_inclusive(char::is_whitespace) {
        if !current.is_empty() && current.chars().count() + word.chars().count() > MAX_SECTION_CHARS
        {
            pieces.push(current.trim_end().to_owned());
            current.clear();
        }
        current.push_str(word);
    }
    if !current.trim().is_empty() {
        pieces.push(current.trim_end().to_owned());
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::tests::adr;

    #[test]
    fn every_non_empty_part_becomes_a_section_under_the_records_header() {
        let mut record = adr("A_ADR_1_retry", "Retry payments", "Charges can fail.");
        record.decisions_taken = "Retry with an idempotency key.".into();
        record.rules = vec!["Never charge twice".into()];
        record.concepts = vec!["Payments".into()];
        let keys: Vec<String> = sections(&record).into_iter().map(|s| s.key).collect();
        assert_eq!(keys, ["summary", "decision", "rules"]);
        let section = &sections(&record)[2];
        let text = indexed_text(&header(&record), section, Some("About double charges."));
        assert_eq!(
            text,
            "Retry payments\nConcepts: Payments\nRules:\nAbout double charges.\n- Never charge twice"
        );
    }

    #[test]
    fn a_record_with_only_a_title_still_has_a_section() {
        let record = adr("A_ADR_1_x", "Only a title", "");
        let found = sections(&record);
        assert_eq!(found.len(), 1);
        assert_eq!(indexed_text(&header(&record), &found[0], None), "Only a title\nProblem statement:");
    }

    #[test]
    fn long_text_is_split_into_numbered_sections_that_fit() {
        let paragraph = "word ".repeat(200); // 1000 characters
        let record = adr("A_ADR_1_x", "Long", &format!("{paragraph}\n\n{paragraph}\n\n{paragraph}"));
        let found = sections(&record);
        let keys: Vec<&str> = found.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, ["summary", "summary#2", "summary#3"]);
        assert!(found.iter().all(|s| s.text.chars().count() <= MAX_SECTION_CHARS));

        let one_huge = "x".repeat(10) + " " + &"word ".repeat(700);
        assert!(hard_split(&one_huge).iter().all(|p| p.chars().count() <= MAX_SECTION_CHARS));
    }

    #[test]
    fn the_hash_follows_the_header_and_the_text() {
        let record = adr("A_ADR_1_x", "Title", "Text");
        let mut renamed = record.clone();
        renamed.title = "Other title".into();
        let mut tagged = record.clone();
        tagged.concepts = vec!["Billing".into()];
        let hash = |a: &AdrDoc| sections(a)[0].hash.clone();
        assert_eq!(hash(&record), hash(&record.clone()));
        assert_ne!(hash(&record), hash(&renamed));
        assert_ne!(hash(&record), hash(&tagged));
    }
}
