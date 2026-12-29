// Copyright (C) 2026 Koimsurai
// SPDX-License-Identifier: AGPL-3.0-only
// Additional terms under section 7 of the license: see NOTICE.

//! Batch rename: the rules a rename dialog applies to a set of names.

/// Letter case a batch rename gives names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenameCase {
    /// As written.
    #[default]
    Unchanged,
    /// In lowercase.
    Lower,
    /// In UPPERCASE.
    Upper,
}

/// Where the number goes in the name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NumberAt {
    /// After the name.
    #[default]
    After,
    /// Before it (after the prefix).
    Before,
}

/// Numbering: a number for each item, padded with zeros.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Numbering {
    /// The first item's number.
    pub start: u64,
    /// Added for each item after it.
    pub step: u64,
    /// Least digits, zero-padded (`001`).
    pub digits: usize,
    /// Where it goes in the name.
    pub at: NumberAt,
}

/// The rules of one batch rename: each empty or unset rule keeps what it doesn't touch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchRename {
    /// Replaced text; empty replaces nothing. `*` matches any run of characters and `?` one.
    pub find: String,
    /// What replaces it: the nth `*` stands for what the nth `*` of `find` matched.
    pub replace: String,
    /// Put before the name.
    pub prefix: String,
    /// Put after the name.
    pub suffix: String,
    /// A number for each item, if numbered.
    pub numbering: Option<Numbering>,
    /// The letter case the name is in, if changed.
    pub case: RenameCase,
    /// The extension every item gets; `None` keeps each one's (folders' and dot names' is empty).
    pub extension: Option<String>,
}

impl BatchRename {
    /// The new name of a file called `name`, the `index`th (from 0) item of the batch.
    pub fn apply(&self, name: &str, index: usize) -> String {
        self.apply_item(name, false, index)
    }

    /// The new name of `name`, the `index`th (from 0) item of the batch: a folder's name has
    /// no extension to split off, so the rules apply to all of it.
    pub fn apply_item(&self, name: &str, is_dir: bool, index: usize) -> String {
        let (stem, ext) = if is_dir {
            (name, "")
        } else {
            split_extension(name)
        };
        let mut stem = if self.find.is_empty() {
            stem.to_owned()
        } else {
            replace_pattern(stem, &self.find, &self.replace)
        };
        match self.case {
            RenameCase::Unchanged => {}
            RenameCase::Lower => stem = stem.to_lowercase(),
            RenameCase::Upper => stem = stem.to_uppercase(),
        }
        if let Some(numbering) = &self.numbering {
            let number = numbering.start + numbering.step * index as u64;
            let number = format!("{number:0width$}", width = numbering.digits);
            match numbering.at {
                NumberAt::After => stem.push_str(&number),
                NumberAt::Before => stem.insert_str(0, &number),
            }
        }
        let ext = self.extension.as_deref().unwrap_or(ext);
        let mut name = format!("{}{stem}{}", self.prefix, self.suffix);
        if !ext.is_empty() {
            name.push('.');
            name.push_str(ext);
        }
        name
    }

    /// What the rules do to each of `names` (the files renamed, in order), checked against
    /// `taken` (the names in the folder that keep theirs): each item's new name and whether it
    /// can be applied.
    pub fn preview(&self, names: &[String], taken: &[String]) -> Vec<Renamed> {
        let items: Vec<(&str, bool)> = names.iter().map(|name| (name.as_str(), false)).collect();
        self.preview_items(&items, taken)
    }

    /// Like [`Self::preview`], for items whose kind is known: each is its name and whether it is
    /// a folder.
    pub fn preview_items(&self, items: &[(&str, bool)], taken: &[String]) -> Vec<Renamed> {
        use std::collections::HashMap;

        let renamed: Vec<String> = items
            .iter()
            .enumerate()
            .map(|(index, &(name, is_dir))| self.apply_item(name, is_dir, index))
            .collect();
        // Windows names ignore case: `Report.DOCX` is `report.docx`.
        let mut counts: HashMap<String, usize> = HashMap::new();
        for name in &renamed {
            *counts.entry(name.to_lowercase()).or_default() += 1;
        }
        let taken: std::collections::HashSet<String> =
            taken.iter().map(|name| name.to_lowercase()).collect();
        items
            .iter()
            .zip(renamed)
            .map(|(&(old, _), new)| {
                let key = new.to_lowercase();
                let state = if new.trim().is_empty() {
                    RenameState::Empty
                } else if new == old {
                    RenameState::Unchanged
                } else if counts.get(&key).is_some_and(|count| *count > 1) || taken.contains(&key) {
                    RenameState::Taken
                } else {
                    RenameState::Ok
                };
                Renamed {
                    old: old.to_owned(),
                    new,
                    state,
                }
            })
            .collect()
    }
}

/// One item's rename in a preview: its name before and after the rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Renamed {
    /// Its name before the rules.
    pub old: String,
    /// Its name after them.
    pub new: String,
    /// Whether it can be applied.
    pub state: RenameState,
}

/// Whether a previewed rename can be applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameState {
    /// A new name, free.
    Ok,
    /// The same name as before: there is nothing to rename.
    Unchanged,
    /// Nothing left of the name.
    Empty,
    /// Another item of the batch, or a file that keeps its name, has it.
    Taken,
}

/// `name` split at its extension (the part after the last dot): a name starting with the dot
/// (`.gitignore`) has none.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot + 1..]),
        _ => (name, ""),
    }
}

/// One piece of a wildcard pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    /// A character matched as it is.
    Char(char),
    /// `*`: any run of characters, as long as the rest still matches.
    Star,
    /// `?`: exactly one character.
    One,
}

impl Token {
    const fn of(c: char) -> Self {
        match c {
            '*' => Self::Star,
            '?' => Self::One,
            c => Self::Char(c),
        }
    }
}

/// `text` with each match of the wildcard `pattern` replaced by `replacement`.
///
/// `*` in the pattern matches any run of characters (the longest that still lets the rest
/// match), `?` exactly one. In the replacement the nth `*` stands for what the nth `*` of the
/// pattern matched; a `?` is written as it is. A pattern without wildcards replaces every
/// occurrence of itself, as [`str::replace`] does.
fn replace_pattern(text: &str, pattern: &str, replacement: &str) -> String {
    if !pattern.contains(['*', '?']) {
        return text.replace(pattern, replacement);
    }
    let tokens: Vec<Token> = pattern.chars().map(Token::of).collect();
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    // What was written is `chars[..kept]`; the search goes on from `at`. A match that follows
    // the previous one empty at its very end adds nothing (`*` after taking all of the name,
    // say): skip it and move one character on.
    let (mut kept, mut at, mut last_end) = (0, 0, None);
    while at <= chars.len() {
        let Some((start, end, captures)) = find_match(&chars, &tokens, at) else {
            break;
        };
        if start == end && last_end == Some(end) {
            at = end + 1;
            continue;
        }
        out.extend(&chars[kept..start]);
        out.push_str(&expand(replacement, &captures));
        kept = end;
        last_end = Some(end);
        // An empty match moves one character on, so the search ends.
        at = if end == start { end + 1 } else { end };
    }
    out.extend(&chars[kept.min(chars.len())..]);
    out
}

/// The leftmost match of `tokens` in `chars`, from `from` on: where it starts and ends, and what
/// each `*` matched.
fn find_match(
    chars: &[char],
    tokens: &[Token],
    from: usize,
) -> Option<(usize, usize, Vec<String>)> {
    for start in from..=chars.len() {
        let mut spans = Vec::new();
        if let Some(end) = match_from(chars, tokens, 0, start, &mut spans) {
            let stars = spans
                .into_iter()
                .map(|(a, b)| chars[a..b].iter().collect())
                .collect();
            return Some((start, end, stars));
        }
    }
    None
}

/// Where `tokens[at..]` matches `chars` from `pos`, if it does: the spans each `*` took are
/// pushed to `stars` in order (and popped again when the rest fails to match).
fn match_from(
    chars: &[char],
    tokens: &[Token],
    at: usize,
    pos: usize,
    stars: &mut Vec<(usize, usize)>,
) -> Option<usize> {
    let Some(token) = tokens.get(at) else {
        return Some(pos);
    };
    match token {
        Token::Char(c) => (chars.get(pos) == Some(c)).then_some(())?,
        Token::One => {
            chars.get(pos)?;
            return match_from(chars, tokens, at + 1, pos + 1, stars);
        }
        Token::Star => {
            // The longest run first, then shorter ones while the rest can't match.
            for end in (pos..=chars.len()).rev() {
                stars.push((pos, end));
                if let Some(found) = match_from(chars, tokens, at + 1, end, stars) {
                    return Some(found);
                }
                stars.pop();
            }
            return None;
        }
    }
    match_from(chars, tokens, at + 1, pos + 1, stars)
}

/// `replacement` with the nth `*` standing for `stars[nth]`; a `*` with no match left is written
/// as it is.
fn expand(replacement: &str, stars: &[String]) -> String {
    let mut out = String::with_capacity(replacement.len());
    let mut stars = stars.iter();
    for c in replacement.chars() {
        match c {
            '*' => match stars.next() {
                Some(star) => out.push_str(star),
                None => out.push('*'),
            },
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(start: u64, step: u64, digits: usize, at: NumberAt) -> Numbering {
        Numbering {
            start,
            step,
            digits,
            at,
        }
    }

    /// Nothing set: every name stays as it is.
    #[test]
    fn no_rules_keep_the_name() {
        let rules = BatchRename::default();
        assert_eq!(rules.apply("report.docx", 3), "report.docx");
        assert_eq!(rules.apply(".gitignore", 0), ".gitignore");
    }

    /// Find and replace works on the name, not the extension; prefix and suffix wrap it.
    #[test]
    fn text_rules_touch_the_name_only() {
        let rules = BatchRename {
            find: "doc".to_owned(),
            replace: "note".to_owned(),
            prefix: "2026-".to_owned(),
            suffix: " (final)".to_owned(),
            ..Default::default()
        };
        assert_eq!(rules.apply("doc.docx", 0), "2026-note (final).docx");
        assert_eq!(rules.apply("doc", 1), "2026-note (final)");
    }

    /// Wildcards: `*` matches any run (the longest that lets the rest match) and `?` one
    /// character; in the replacement, `*` is what the pattern's `*` matched.
    #[test]
    fn wildcards_match_and_carry_over() {
        let rules = BatchRename {
            find: "*√√".to_owned(),
            replace: "*".to_owned(),
            ..Default::default()
        };
        assert_eq!(rules.apply("doc-√√√", 0), "doc-√");
        let rules = BatchRename {
            find: "a?c".to_owned(),
            replace: "x".to_owned(),
            ..Default::default()
        };
        assert_eq!(rules.apply("abc.txt", 0), "x.txt");
        // Each `*` of the replacement stands for the `*` in the same place of the pattern.
        let rules = BatchRename {
            find: "*-*".to_owned(),
            replace: "*_*".to_owned(),
            ..Default::default()
        };
        assert_eq!(rules.apply("a-b-c", 0), "a-b_c");
        // A `*` with no match left is written as it is.
        let rules = BatchRename {
            find: "a*".to_owned(),
            replace: "*_*".to_owned(),
            ..Default::default()
        };
        assert_eq!(rules.apply("abc", 0), "bc_*");
    }

    /// Replacing `*` with `*-C#` appends the suffix once: the match has taken the whole name,
    /// so an empty match at its end adds nothing.
    #[test]
    fn a_full_wildcard_match_does_not_repeat_the_replacement() {
        let rules = BatchRename {
            find: "*".to_owned(),
            replace: "*-C#".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            rules.apply("多语种语音转写识别软件", 0),
            "多语种语音转写识别软件-C#"
        );
        assert_eq!(rules.apply("name.txt", 0), "name-C#.txt");

        let rules = BatchRename {
            find: "a*".to_owned(),
            replace: "*-C#".to_owned(),
            ..Default::default()
        };
        assert_eq!(rules.apply("aaa", 0), "aa-C#");
    }

    /// A folder's name has no extension: find and replace touches all of it, dots included.
    #[test]
    fn folder_names_have_no_extension() {
        let rules = BatchRename {
            find: "*".to_owned(),
            replace: "*-C#".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            rules.apply_item("运维日志分析处理系统V1.0", true, 0),
            "运维日志分析处理系统V1.0-C#"
        );
        assert_eq!(
            rules.apply_item("运维日志分析处理系统V1.0", false, 0),
            "运维日志分析处理系统V1-C#.0"
        );
        let rows = rules.preview_items(&[("folder.v1", true)], &[]);
        assert_eq!(rows[0].new, "folder.v1-C#");
    }

    /// Numbering runs with the item's place, padded, before or after the name.
    #[test]
    fn numbering_runs_with_the_batch() {
        let rules = BatchRename {
            numbering: Some(numbered(1, 2, 3, NumberAt::After)),
            ..Default::default()
        };
        assert_eq!(rules.apply("a.png", 0), "a001.png");
        assert_eq!(rules.apply("b.png", 1), "b003.png");
        let rules = BatchRename {
            prefix: "img_".to_owned(),
            numbering: Some(numbered(10, 1, 2, NumberAt::Before)),
            ..Default::default()
        };
        assert_eq!(rules.apply("a.png", 2), "img_12a.png");
    }

    /// Case and extension: the case is the name's, and the extension can be replaced (or
    /// removed with an empty one), for every item.
    #[test]
    fn case_and_extension_rules() {
        let rules = BatchRename {
            case: RenameCase::Upper,
            extension: Some("jpeg".to_owned()),
            ..Default::default()
        };
        assert_eq!(rules.apply("photo.png", 0), "PHOTO.jpeg");
        let rules = BatchRename {
            extension: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(rules.apply("notes.txt", 0), "notes");
    }

    /// A preview says which renames can be applied: not one another item takes, nor one
    /// already in the folder (in any case), nor one with nothing left of it; unchanged names
    /// are marked as such.
    #[test]
    fn a_preview_marks_what_cannot_be_applied() {
        let rules = BatchRename {
            find: "a".to_owned(),
            replace: "b".to_owned(),
            ..Default::default()
        };
        let names = ["a.txt".to_owned(), "ab.txt".to_owned(), "c.txt".to_owned()];
        let rows = rules.preview(&names, &[]);
        assert_eq!(rows[0].new, "b.txt");
        assert_eq!(rows[0].state, RenameState::Ok);
        assert_eq!(rows[1].state, RenameState::Ok);
        assert_eq!(rows[2].state, RenameState::Unchanged);

        // A file that keeps its name has it, whatever its case.
        let rows = rules.preview(&names, &["B.TXT".to_owned()]);
        assert_eq!(rows[0].state, RenameState::Taken);

        // Two items renamed to one name: neither can be applied.
        let rules = BatchRename {
            extension: Some("md".to_owned()),
            ..Default::default()
        };
        let rows = rules.preview(&["a.txt".to_owned(), "a.doc".to_owned()], &[]);
        assert_eq!(rows[0].new, "a.md");
        assert_eq!(rows[1].state, RenameState::Taken);
        assert_eq!(rows[0].state, RenameState::Taken);

        // Nothing left of the name.
        let rules = BatchRename {
            find: "a".to_owned(),
            extension: Some(String::new()),
            ..Default::default()
        };
        assert_eq!(
            rules.preview(&["a.txt".to_owned()], &[])[0].state,
            RenameState::Empty
        );
    }
}
