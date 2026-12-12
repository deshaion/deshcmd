//! Pattern parsing, preview, and validation for batch renames.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use regex::{Regex, RegexBuilder};

pub const DEFAULT_PATTERN: &str = "[F]";

#[derive(Clone, Debug, Default)]
pub struct Replacement {
    pub find: String,
    pub replace: String,
    pub match_case: bool,
    pub regex: bool,
}

impl Replacement {
    pub fn expression(&self) -> String {
        let find = serde_json::Value::String(self.find.clone());
        let replace = serde_json::Value::String(self.replace.clone());
        format!("{{{find}:{replace}{}}}", self.modifiers())
    }

    pub fn modifiers(&self) -> &'static str {
        match (self.regex, self.match_case) {
            (false, false) => "",
            (true, false) => "|.*",
            (false, true) => "|Aa",
            (true, true) => "|.*|Aa",
        }
    }

    fn compile(&self) -> Result<Regex, String> {
        if self.find.is_empty() {
            return Err("Enter text to find".into());
        }
        let pattern = if self.regex {
            self.find.clone()
        } else {
            regex::escape(&self.find)
        };
        RegexBuilder::new(&pattern)
            .case_insensitive(!self.match_case)
            .build()
            .map_err(|error| error.to_string())
    }

    pub fn validate(&self) -> Result<(), String> {
        self.compile().map(|_| ())
    }
}

/// Returns the complete rules in an expression, even while the rest is being edited.
pub fn replacement_spans(expression: &str) -> Vec<(Range<usize>, Replacement)> {
    let mut spans = Vec::new();
    let mut index = 0;
    while index < expression.len() {
        let rest = &expression[index..];
        let length = match rest.as_bytes()[0] {
            b'\\' => rest.chars().take(2).map(char::len_utf8).sum(),
            b'[' => rest.find(']').map_or(1, |end| end + 1),
            b'{' => match read_rule(rest) {
                Ok((length, rule)) => {
                    spans.push((index..index + length, rule));
                    length
                }
                Err(_) => 1,
            },
            _ => rest.chars().next().map_or(1, char::len_utf8),
        };
        index += length;
    }
    spans
}

fn read_rule(text: &str) -> Result<(usize, Replacement), String> {
    read_compact_rule(text).ok_or_else(|| {
        r#"Invalid replacement rule. Use {"find":"replace"} with optional |.* or |Aa"#.into()
    })
}

fn read_compact_rule(text: &str) -> Option<(usize, Replacement)> {
    fn string(text: &str) -> Option<(String, &str)> {
        let text = text.trim_start();
        let mut stream = serde_json::Deserializer::from_str(text).into_iter::<String>();
        let value = stream.next()?.ok()?;
        Some((value, &text[stream.byte_offset()..]))
    }

    let (find, rest) = string(text.strip_prefix('{')?)?;
    let (replace, mut rest) = string(rest.trim_start().strip_prefix(':')?)?;
    let mut rule = Replacement {
        find,
        replace,
        ..Replacement::default()
    };
    while let Some(flags) = rest.trim_start().strip_prefix('|') {
        let flags = flags.trim_start();
        let end = flags
            .find(|ch: char| ch.is_whitespace() || ch == '|' || ch == '}')
            .unwrap_or(flags.len());
        match &flags[..end] {
            ".*" if !rule.regex => rule.regex = true,
            "Aa" if !rule.match_case => rule.match_case = true,
            _ => return None,
        }
        rest = &flags[end..];
    }
    let rest = rest.trim_start().strip_prefix('}')?;
    Some((text.len() - rest.len(), rule))
}

enum Transform {
    Upper,
    Lower,
    Title,
    Trim,
    Capitalize,
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

struct Token {
    name: String,
    offset: isize,
    length: usize,
    parent: usize,
    counter: Option<(u64, usize, u64)>,
    transforms: Vec<Transform>,
}

impl Token {
    fn parse(text: &str) -> Result<Self, String> {
        let mut parts = text.split('|').map(str::trim);
        let mut fields = parts.next().unwrap_or_default().split(':');
        let name = fields.next().unwrap_or_default().to_ascii_uppercase();
        let first = fields.next();
        let second = fields.next();
        let invalid = || format!("Invalid token [{text}]");
        if fields.next().is_some() {
            return Err(invalid());
        }
        let mut token = Self {
            name,
            offset: 1,
            length: usize::MAX,
            parent: 1,
            counter: None,
            transforms: Vec::new(),
        };
        match token.name.as_str() {
            "C" => {
                let start = first.unwrap_or("1");
                if start.len() > 64 || !start.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(invalid());
                }
                let step = second.unwrap_or("1").parse().map_err(|_| invalid())?;
                token.counter = Some((start.parse().map_err(|_| invalid())?, start.len(), step));
            }
            "P" if first.is_some()
                && second.is_none()
                && !first.unwrap_or_default().starts_with('-') =>
            {
                token.parent = first.unwrap_or_default().parse().map_err(|_| invalid())?;
                if token.parent == 0 {
                    return Err(invalid());
                }
            }
            "N" | "E" | "F" | "P" | "D" | "T" | "CD" => {
                if let Some(start) = first {
                    token.offset = start.parse().map_err(|_| invalid())?;
                    if token.offset == 0 {
                        return Err(invalid());
                    }
                }
                if let Some(length) = second {
                    token.length = length.parse().map_err(|_| invalid())?;
                }
            }
            _ => return Err(invalid()),
        }
        for part in parts {
            token.transforms.push(match part {
                "upper" => Transform::Upper,
                "lower" => Transform::Lower,
                "title" => Transform::Title,
                "trim" => Transform::Trim,
                "capitalize" => Transform::Capitalize,
                _ => return Err(invalid()),
            });
        }
        Ok(token)
    }

    fn expand(&self, item: &Item, index: usize) -> Result<String, String> {
        let path = &item.path;
        let time = |value: Option<DateTime<Local>>, format| {
            value.map_or_else(String::new, |time| time.format(format).to_string())
        };
        let value = match self.name.as_str() {
            "N" => path.file_stem(),
            "E" => path.extension(),
            "F" => path.file_name(),
            "P" => path.ancestors().nth(self.parent).and_then(Path::file_name),
            "D" => return Ok(self.process(time(item.modified, "%Y-%m-%d"))),
            "T" => return Ok(self.process(time(item.modified, "%H-%M-%S"))),
            "CD" => return Ok(self.process(time(item.created, "%Y-%m-%d"))),
            _ => {
                let (start, width, step) = self.counter.ok_or("Invalid counter")?;
                let count = step
                    .checked_mul(index as u64)
                    .and_then(|delta| start.checked_add(delta))
                    .ok_or("Counter exceeds its maximum value")?;
                return Ok(self.process(format!("{count:0width$}")));
            }
        };
        Ok(self.process(
            value
                .unwrap_or_default()
                .to_str()
                .ok_or("Filename is not valid Unicode")?
                .into(),
        ))
    }

    fn process(&self, mut value: String) -> String {
        if self.offset != 1 || self.length != usize::MAX {
            let start = if self.offset < 0 {
                value
                    .chars()
                    .count()
                    .saturating_sub(self.offset.unsigned_abs())
            } else {
                self.offset as usize - 1
            };
            value = value.chars().skip(start).take(self.length).collect();
        }
        for transform in &self.transforms {
            value = match transform {
                Transform::Upper => value.to_uppercase(),
                Transform::Lower => value.to_lowercase(),
                Transform::Trim => value.trim().into(),
                Transform::Capitalize => capitalize(&value),
                Transform::Title => {
                    let mut first = true;
                    let mut output = String::new();
                    for ch in value.chars() {
                        if ch.is_alphanumeric() {
                            if first {
                                output.extend(ch.to_uppercase());
                            } else {
                                output.extend(ch.to_lowercase());
                            }
                            first = false;
                        } else {
                            output.push(ch);
                            first = true;
                        }
                    }
                    output
                }
            };
        }
        value
    }
}

enum Part {
    Literal(char),
    Variable(Token),
}

pub struct Pattern {
    parts: Vec<Part>,
    rules: Vec<(Regex, Replacement)>,
}

impl Pattern {
    pub fn parse(mut text: &str) -> Result<Self, String> {
        let mut pattern = Self {
            parts: Vec::new(),
            rules: Vec::new(),
        };
        while let Some(ch) = text.chars().next() {
            let input = text;
            text = &text[ch.len_utf8()..];
            match ch {
                '[' => {
                    let (token, rest) = text.split_once(']').ok_or("Close the variable with ]")?;
                    pattern.parts.push(Part::Variable(Token::parse(token)?));
                    text = rest;
                }
                '{' => {
                    let (length, rule) = read_rule(input)?;
                    pattern.rules.push((rule.compile()?, rule));
                    text = &input[length..];
                }
                '\\' => {
                    let escaped = text.chars().next().ok_or("Incomplete escape")?;
                    pattern.parts.push(Part::Literal(escaped));
                    text = &text[escaped.len_utf8()..];
                }
                _ => pattern.parts.push(Part::Literal(ch)),
            }
        }
        Ok(pattern)
    }

    pub fn expand(&self, item: &Item, index: usize) -> Result<String, String> {
        let mut name = String::new();
        for part in &self.parts {
            match part {
                Part::Literal(ch) => name.push(*ch),
                Part::Variable(token) => name.push_str(&token.expand(item, index)?),
            }
        }
        for (regex, rule) in &self.rules {
            let replaced = if rule.regex {
                regex.replace_all(&name, rule.replace.as_str())
            } else {
                regex.replace_all(&name, regex::NoExpand(&rule.replace))
            };
            name = replaced.into_owned();
        }
        Ok(name)
    }
}

pub struct Item {
    pub path: PathBuf,
    modified: Option<DateTime<Local>>,
    created: Option<DateTime<Local>>,
}

pub struct Selection {
    pub items: Vec<Item>,
    occupied: HashSet<PathBuf>,
}

pub struct PreviewRow {
    pub name: String,
    pub target: Option<PathBuf>,
    pub error: Option<&'static str>,
}

impl Selection {
    pub fn read(paths: Vec<PathBuf>) -> io::Result<Self> {
        let mut items = Vec::with_capacity(paths.len());
        let mut parents = HashSet::new();
        let mut occupied = HashSet::new();
        for path in paths {
            let metadata = path.symlink_metadata()?;
            if let Some(parent) = path.parent()
                && parents.insert(parent.to_path_buf())
            {
                for entry in fs::read_dir(parent)? {
                    occupied.insert(entry?.path());
                }
            }
            items.push(Item {
                path,
                modified: metadata.modified().ok().map(DateTime::from),
                created: metadata.created().ok().map(DateTime::from),
            });
        }
        Ok(Self { items, occupied })
    }

    pub fn preview(&self, pattern: &Pattern) -> Result<Vec<PreviewRow>, String> {
        let mut rows = Vec::with_capacity(self.items.len());
        let mut counts = HashMap::new();
        let mut moving = HashSet::new();
        for (index, item) in self.items.iter().enumerate() {
            let name = pattern.expand(item, index)?;
            let target = valid_name(&name).then(|| item.path.with_file_name(&name));
            if let Some(target) = &target {
                *counts.entry(target.clone()).or_insert(0) += 1;
                if *target != item.path {
                    moving.insert(item.path.clone());
                }
            }
            rows.push(PreviewRow {
                name,
                target,
                error: None,
            });
        }
        for (item, row) in self.items.iter().zip(&mut rows) {
            row.error = match &row.target {
                None => Some("Invalid filename"),
                Some(target) if counts[target] > 1 => Some("Duplicate destination"),
                Some(target)
                    if *target != item.path
                        && self.occupied.contains(target)
                        && !moving.contains(target) =>
                {
                    Some("Name already in use")
                }
                _ => None,
            };
        }
        Ok(rows)
    }
}

pub(crate) fn valid_name(name: &str) -> bool {
    let path = Path::new(name);
    if name.trim().is_empty() || name.contains('\0') || path.file_name() != Some(name.as_ref()) {
        return false;
    }
    #[cfg(windows)]
    {
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        if name.ends_with([' ', '.'])
            || name
                .chars()
                .any(|ch| ch < ' ' || "<>:\"/\\|?*".contains(ch))
            || matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|number| {
                    matches!(
                        number,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item() -> Item {
        let time = DateTime::parse_from_rfc3339("2026-12-10T17:30:00+00:00").unwrap();
        Item {
            path: PathBuf::from("Pictures/Vacation/Étoile.JPG"),
            modified: Some(time.with_timezone(&Local)),
            created: None,
        }
    }

    #[test]
    fn expands_composable_tokens_and_unicode_substrings() {
        let item = item();
        let pattern =
            Pattern::parse("[P:2]_[P:1:3]_[N:1:3|lower]_[N:3]_[N:-3]_[C:001:5].[E:1:2|lower]")
                .unwrap();
        assert_eq!(
            pattern.expand(&item, 2).unwrap(),
            "Pictures_Vac_éto_oile_ile_011.jp"
        );
        assert_eq!(
            Pattern::parse("[D]_[T]_[CD]")
                .unwrap()
                .expand(&item, 0)
                .unwrap(),
            item.modified
                .unwrap()
                .format("%Y-%m-%d_%H-%M-%S_")
                .to_string()
        );
        for invalid in ["[N:0]", "[C:-1]", "[P:0]", "[X]", "[E|foo]", "[N"] {
            assert!(Pattern::parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn replacement_rules_round_trip_and_run_left_to_right() {
        let expression = r#"[F]{"étoile":"x[}"}{"(x)\\[\\}":"${1}y"|Aa|.*}"#;
        let spans = replacement_spans(expression);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].1.replace, "x[}");
        assert_eq!(spans[1].0.end, expression.len());
        assert_eq!(spans[1].1.expression(), r#"{"(x)\\[\\}":"${1}y"|.*|Aa}"#);
        assert_eq!(
            Pattern::parse(expression)
                .unwrap()
                .expand(&item(), 0)
                .unwrap(),
            "xy.JPG"
        );
        for invalid in [
            r#"[F]{"x":"y"|unknown}"#,
            r#"[F]{"x":"y"|regex}"#,
            r#"[F]{"x":"y"|case}"#,
            r#"[F]{"x":"y"|.*|.*}"#,
            r#"[F]{"find":"x","replace":"y","regex":true}"#,
        ] {
            assert!(Pattern::parse(invalid).is_err(), "{invalid}");
        }
        let case_sensitive = Replacement {
            find: "étoile".into(),
            replace: "$1".into(),
            match_case: true,
            regex: false,
        };
        let expression = format!("[F]{}", case_sensitive.expression());
        assert_eq!(
            Pattern::parse(&expression)
                .unwrap()
                .expand(&item(), 0)
                .unwrap(),
            "Étoile.JPG"
        );
    }

    #[test]
    fn preview_distinguishes_cycles_duplicates_and_occupied_names() {
        let folder = tempfile::tempdir().unwrap();
        let a = folder.path().join("a.txt");
        let b = folder.path().join("b.txt");
        for path in [&a, &b, &folder.path().join("existing.txt")] {
            fs::write(path, "").unwrap();
        }
        let selection = Selection::read(vec![a.clone(), b.clone()]).unwrap();
        let preview = |text| selection.preview(&Pattern::parse(text).unwrap()).unwrap();
        let rows = preview(r#"[F]{"a.txt":"tmp"}{"b.txt":"a.txt"}{"tmp":"b.txt"}"#);
        assert_eq!(rows[0].target.as_ref(), Some(&b));
        assert_eq!(rows[1].target.as_ref(), Some(&a));
        assert!(rows.iter().all(|row| row.error.is_none()));
        assert!(
            preview("same.txt")
                .iter()
                .all(|row| row.error == Some("Duplicate destination"))
        );
        assert_eq!(
            preview(r#"[F]{"a.txt":"existing.txt"}"#)[0].error,
            Some("Name already in use")
        );
        assert_eq!(preview("dir/file")[0].error, Some("Invalid filename"));
    }
}
