//! Rust port of `domain/.../chapter/service/ChapterRecognition.kt` and `MissingChapters.kt`.
//! Adapted from https://github.com/mihonapp/mihon (Apache-2.0).

use regex::Regex;
use std::sync::LazyLock;

const NUMBER_PATTERN: &str = r"([0-9]+)(\.[0-9]+)?(\.?[a-z]+)?";

static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(NUMBER_PATTERN).unwrap());
// Kotlin `basic` uses a lookbehind `(?<=ch\.)`; the regex crate has no lookaround, so we anchor after "ch.".
static BASIC_ANCHORED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("^ *{NUMBER_PATTERN}")).unwrap());
static UNWANTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:ver|version)[^a-z]?[0-9]+").unwrap());
static UNWANTED_WHITESPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s(extra|special|omake)").unwrap());
static VOLUME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:(?:vol(?:ume)?|season)[^a-z0-9]? *|[vs]\.?)([0-9]+(?:\.[0-9]+)?)\b").unwrap()
});
static PART: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bpart\.? *([0-9]+|i{1,3}|iv|vi{0,3}|ix|x)\b").unwrap());
static ANY_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+(?:\.[0-9]+)?").unwrap());
static CHAPTER_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\b(?:ch|chap|chapter|ep|episode)\.? *|#)$").unwrap());
static BONUS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:extra|bonus|omake|special|side ?story|afterword|interlude)").unwrap()
});
static PROLOGUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:prologue|one.?shot|pilot)\b").unwrap());
// Chapter.numberPattern in Chapter.kt
// Chapter.numberPattern in Chapter.kt, anchored because Kotlin checks it with Regex.matches (full match).
static CHAPTER_NUMBER_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^-?[0-9]+(?:\.[0-9]+)?[a-z]?$").unwrap());

const ROMAN_NUMERALS: [&str; 10] = ["i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x"];

/// The volume and chapter number recognized for a chapter, e.g. `"10.5"` or `"19a"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterNumbering {
    pub volume: Option<String>,
    pub chapter: Option<String>,
}

/// The subset of Mihon's `Chapter` that chapter recognition reads.
#[derive(Debug, Clone, Default)]
pub struct ChapterInput {
    pub name: String,
    /// Chapter number string, or `None`/`Some("nan")` when unknown.
    pub number: Option<String>,
    /// Volume string, or `None`/`Some("nan")` when unknown.
    pub volume: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RecognizedNumber {
    value: f64,
    letter: Option<char>,
}

impl RecognizedNumber {
    fn display(self) -> String {
        let mut out = format_decimal(self.value);
        if let Some(letter) = self.letter {
            out.push(letter);
        }
        out
    }
}

/// Port of `parseChapterNumbers`: chapters are given from the most to the least recent.
pub fn parse_chapter_numbers(
    manga_title: &str,
    chapters: &[ChapterInput],
) -> Vec<ChapterNumbering> {
    let names: Vec<String> = chapters
        .iter()
        .map(|c| clean_name(manga_title, &c.name))
        .collect();
    let shared_numbers = find_shared_numbers(&names, chapters);
    let mut chapter_numbers: Vec<Option<RecognizedNumber>> = chapters
        .iter()
        .enumerate()
        .map(
            |(i, chapter)| match known_chapter_number(chapter.number.as_deref()) {
                Some(number) => Some(recognized_from_string(number)),
                None => parse_name(&remove_ranges(&names[i], &shared_numbers[i])),
            },
        )
        .collect();
    let source_volumes: Vec<Option<&str>> = chapters
        .iter()
        .map(|c| {
            c.volume
                .as_deref()
                .filter(|v| CHAPTER_NUMBER_PATTERN.is_match(v))
        })
        .collect();
    let mut volumes: Vec<Option<f64>> = (0..chapters.len())
        .map(|i| {
            source_volumes[i]
                .map(to_double)
                .or_else(|| VOLUME.captures(&names[i]).map(|c| to_double(&c[1])))
        })
        .collect();

    fill_chapter_numbers(&names, &mut chapter_numbers, &mut volumes);
    (0..chapters.len())
        .map(|i| ChapterNumbering {
            volume: source_volumes[i]
                .map(str::to_owned)
                .or_else(|| volumes[i].map(format_decimal)),
            chapter: chapter_numbers[i].map(RecognizedNumber::display),
        })
        .collect()
}

/// Returns `number`, a number of a `ChapterNumbering`, as a double. A letter counts only without
/// decimals, from .1 for `a` up to .9 for `i`, e.g. `19a` -> 19.1 and `1.5a` -> 1.5. Anything that is
/// not a number is -1, the unknown chapter number.
pub fn to_double(number: &str) -> f64 {
    to_double_checked(number).unwrap_or(-1.0)
}

/// Reverse of `to_double` save for letters, `None` for an unknown number.
pub fn from_double(chapter_number: f64) -> Option<String> {
    if !chapter_number.is_finite() || !is_known(chapter_number) {
        return None;
    }
    let formatted = format!("{:.3}", chapter_number);
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    Some(if trimmed == "-0" || trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    })
}

/// Kotlin's `DecimalFormat("#.###", Locale.ROOT)`: up to three decimals, no trailing zeros.
fn format_decimal(value: f64) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    let formatted = format!("{:.3}", value);
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_known(value: f64) -> bool {
    value == -2.0 || value > -1.0
}

fn known_chapter_number(number: Option<&str>) -> Option<&str> {
    let number = number?;
    if CHAPTER_NUMBER_PATTERN.is_match(number) {
        let value = to_double_checked(number)?;
        is_known(value).then_some(number)
    } else {
        None
    }
}

fn to_double_checked(number: &str) -> Option<f64> {
    let letter = number.chars().last().filter(|c| c.is_alphabetic());
    let numeric = match letter {
        Some(l) => &number[..number.len() - l.len_utf8()],
        None => number,
    };
    let value: f64 = numeric.parse().ok()?;
    Some(match letter {
        Some(l) => {
            let tenths = l as i32 - 'a' as i32 + 1;
            if tenths < 10 && !number.contains('.') {
                value + tenths as f64 / 10.0
            } else {
                value
            }
        }
        None => value,
    })
}

fn recognized_from_string(number: &str) -> RecognizedNumber {
    let letter = number.chars().last().filter(|c| c.is_alphabetic());
    let numeric = match letter {
        Some(l) => &number[..number.len() - l.len_utf8()],
        None => number,
    };
    RecognizedNumber {
        value: numeric.parse().expect("validated number"),
        letter,
    }
}

fn clean_name(manga_title: &str, chapter_name: &str) -> String {
    chapter_name
        .to_lowercase()
        .replace(&manga_title.to_lowercase(), "")
}

/// Replaces the given char ranges `[start, end)` with single spaces, from the last to the first.
fn remove_ranges(name: &str, ranges: &[(usize, usize)]) -> String {
    let mut chars: Vec<char> = name.chars().collect();
    let mut sorted = ranges.to_vec();
    sorted.sort_by(|a, b| b.0.cmp(&a.0));
    for (start, end) in sorted {
        if start <= end && end <= chars.len() {
            chars.splice(start..end, std::iter::once(' '));
        }
    }
    chars.into_iter().collect()
}

fn char_index(s: &str, byte_index: usize) -> usize {
    s[..byte_index].chars().count()
}

fn find_shared_numbers(names: &[String], chapters: &[ChapterInput]) -> Vec<Vec<(usize, usize)>> {
    let matches: Vec<Vec<(String, usize, usize)>> = names
        .iter()
        .map(|name| {
            ANY_NUMBER
                .find_iter(name)
                .map(|m| (m.as_str().to_string(), m.start(), m.end()))
                .collect()
        })
        .collect();
    let mut shared_numbers: Vec<Vec<(usize, usize)>> = vec![Vec::new(); names.len()];
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for index in 0..names.len() {
        if known_chapter_number(chapters[index].number.as_deref()).is_some() {
            continue;
        }
        let key = ANY_NUMBER.replace_all(&names[index], "#").into_owned();
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, group)) => group.push(index),
            None => groups.push((key, vec![index])),
        }
    }
    for (_, group) in groups.into_iter().filter(|(_, g)| g.len() >= 3) {
        let first = &matches[group[0]];
        let mut shared_slots = Vec::new();
        let mut other_slots = Vec::new();
        for slot in 0..first.len() {
            let all_equal = group
                .iter()
                .all(|&i| matches[i].get(slot).is_some_and(|m| m.0 == first[slot].0));
            if all_equal {
                shared_slots.push(slot);
            } else {
                other_slots.push(slot);
            }
        }
        if other_slots.is_empty() {
            continue;
        }
        let first_name = &names[group[0]];
        let removable_slots: Vec<usize> = shared_slots
            .into_iter()
            .filter(|&slot| {
                let prefix = &first_name[..first[slot].1];
                !CHAPTER_PREFIX.is_match(prefix)
            })
            .collect();
        for &index in &group {
            shared_numbers[index] = removable_slots
                .iter()
                .map(|&slot| {
                    let (_, start, end) = &matches[index][slot];
                    (
                        char_index(&names[index], *start),
                        char_index(&names[index], *end),
                    )
                })
                .collect();
        }
    }
    shared_numbers
}

fn fill_chapter_numbers(
    names: &[String],
    chapter_numbers: &mut [Option<RecognizedNumber>],
    volumes: &mut [Option<f64>],
) {
    for (first, end) in null_runs(chapter_numbers) {
        let count = end - first;
        let newer = if first > 0 {
            chapter_numbers[first - 1].filter(|n| n.value >= 0.0)
        } else {
            None
        };
        let older = chapter_numbers
            .get(end)
            .copied()
            .flatten()
            .filter(|n| n.value >= 0.0);
        let older_volume = volumes.get(end).copied().flatten();
        let bonuses = (first..end).filter(|&i| BONUS.is_match(&names[i])).count();

        if let (Some(newer), Some(older)) = (newer, older) {
            let is_same_volume = volumes[first - 1] == older_volume
                && is_within_volume(volumes, first, end, older_volume);
            if newer.value <= older.value || !is_same_volume {
                continue;
            }
            let is_whole = newer.letter.is_none()
                && older.letter.is_none()
                && newer.value % 1.0 == 0.0
                && older.value % 1.0 == 0.0;
            if bonuses == 0 && is_whole && newer.value - older.value - 1.0 == count as f64 {
                for i in first..end {
                    chapter_numbers[i] = Some(RecognizedNumber {
                        value: older.value + (end - i) as f64,
                        letter: None,
                    });
                }
            } else {
                let upper = newer.value.min(older.value.floor() + 1.0);
                fill_between(chapter_numbers, first, end, older.value, upper);
            }
        } else if let Some(older) = older {
            if bonuses < count || !is_within_volume(volumes, first, end, older_volume) {
                continue;
            }
            fill_between(
                chapter_numbers,
                first,
                end,
                older.value,
                older.value.floor() + 1.0,
            );
        } else if let Some(newer) = newer {
            if newer.value > 0.0 {
                for i in first..end {
                    if PROLOGUE.is_match(&names[i]) {
                        chapter_numbers[i] = Some(RecognizedNumber {
                            value: 0.0,
                            letter: None,
                        });
                        if volumes[i].is_none() && volumes[first - 1].is_some() {
                            volumes[i] = Some(0.0);
                        }
                    }
                }
            }
        }
    }
}

/// Ranges `[start, end)` of consecutive chapters without a number.
fn null_runs(numbers: &[Option<RecognizedNumber>]) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut start = 0;
    while start < numbers.len() {
        if numbers[start].is_some() {
            start += 1;
            continue;
        }
        let end = (start..numbers.len())
            .find(|&i| numbers[i].is_some())
            .unwrap_or(numbers.len());
        runs.push((start, end));
        start = end;
    }
    runs
}

fn is_within_volume(
    volumes: &[Option<f64>],
    first: usize,
    end: usize,
    volume: Option<f64>,
) -> bool {
    (first..end).all(|i| volumes[i].is_none() || volumes[i] == volume)
}

fn fill_between(
    chapter_numbers: &mut [Option<RecognizedNumber>],
    first: usize,
    end: usize,
    lower: f64,
    upper: f64,
) {
    let count = end - first;
    let tenths: Vec<f64> = (5..=9)
        .map(|it| lower.floor() + it as f64 / 10.0)
        .filter(|&it| it > lower && it < upper)
        .collect();
    if tenths.len() >= count {
        for (index, chapter) in (first..end).rev().enumerate() {
            chapter_numbers[chapter] = Some(RecognizedNumber {
                value: (tenths[index] * 10.0).round_ties_even() / 10.0,
                letter: None,
            });
        }
        return;
    }
    let step = (upper - lower) / (count as f64 + 1.0);
    for it in first..end {
        let raw = lower + step * (end - it) as f64;
        chapter_numbers[it] = Some(RecognizedNumber {
            value: (raw * 1000.0).round_ties_even() / 1000.0,
            letter: None,
        });
    }
}

fn parse_name(name: &str) -> Option<RecognizedNumber> {
    let without_volume = VOLUME.replace_all(name, " ");
    let part_match = PART.captures(&without_volume);
    let part_letter = part_match
        .as_ref()
        .and_then(|c| c.get(1))
        .and_then(|m| parse_part(m.as_str()))
        .filter(|&n| (1..=26).contains(&n))
        .map(|n| (b'a' + (n - 1) as u8) as char);
    if let (Some(part_match), Some(part_letter)) = (part_match, part_letter) {
        let whole = part_match.get(0).unwrap();
        let start = char_index(&without_volume, whole.start());
        let end = char_index(&without_volume, whole.end());
        let stripped = remove_ranges(&without_volume, &[(start, end)]);
        if let Some(number) = parse_number(&stripped) {
            // A letter written in the number is what the source numbers the chapter by.
            return Some(if number.letter.is_none() {
                RecognizedNumber {
                    letter: Some(part_letter),
                    ..number
                }
            } else {
                number
            });
        }
    }
    parse_number(&without_volume)
}

fn parse_part(part: &str) -> Option<i32> {
    if let Ok(number) = part.parse::<i32>() {
        return Some(number);
    }
    ROMAN_NUMERALS
        .iter()
        .position(|&r| r == part)
        .map(|i| i as i32 + 1)
}

fn find_basic(s: &str) -> Option<regex::Captures<'_>> {
    for (idx, _) in s.match_indices("ch.") {
        let after = idx + 3;
        if let Some(caps) = BASIC_ANCHORED.captures(&s[after..]) {
            return Some(caps);
        }
    }
    None
}

fn parse_number(name: &str) -> Option<RecognizedNumber> {
    let trimmed = name.trim().replace([',', '-'], ".");
    let clean_name = UNWANTED_WHITESPACE.replace_all(&trimmed, "$1");
    let numbers: Vec<_> = NUMBER.captures_iter(&clean_name).collect();
    if numbers.len() > 1 {
        let without_tags = UNWANTED.replace_all(&clean_name, "");
        if let Some(caps) = find_basic(&without_tags).or_else(|| NUMBER.captures(&without_tags)) {
            return Some(captures_to_recognized(&caps));
        }
    }
    numbers.first().map(|c| captures_to_recognized(c))
}

fn captures_to_recognized(caps: &regex::Captures<'_>) -> RecognizedNumber {
    let whole = caps.get(1).map_or("", |m| m.as_str());
    let decimal = caps.get(2).map_or("", |m| m.as_str());
    let alpha = caps.get(3).map_or("", |m| m.as_str());
    let value = whole.parse::<f64>().unwrap_or(0.0) + decimal.parse::<f64>().unwrap_or(0.0);
    if decimal.is_empty() && alpha.contains("extra") {
        RecognizedNumber {
            value: value + 0.99,
            letter: None,
        }
    } else if decimal.is_empty() && alpha.contains("omake") {
        RecognizedNumber {
            value: value + 0.98,
            letter: None,
        }
    } else if decimal.is_empty() && alpha.contains("special") {
        RecognizedNumber {
            value: value + 0.97,
            letter: None,
        }
    } else {
        let mut chars = alpha.trim_start_matches('.').chars();
        let letter = match (chars.next(), chars.next()) {
            (Some(c), None) if ('a'..='i').contains(&c) => Some(c),
            _ => None,
        };
        RecognizedNumber { value, letter }
    }
}

/// Port of `MissingChapters.kt`: counts whole chapters missing between the given chapter numbers.
pub fn missing_chapters_count(numbers: &[f64]) -> i32 {
    let mut chapters: Vec<i32> = numbers
        .iter()
        .copied()
        .filter(|&n| n != -1.0)
        .map(|n| n as i32)
        .collect();
    chapters.sort_unstable();
    chapters.dedup();
    let mut missing = 0;
    let mut previous = 0;
    for current in chapters {
        if current > previous + 1 {
            missing = current.saturating_sub(previous).saturating_add(missing) - 1;
        }
        previous = current;
    }
    missing
}

/// Port of `calculateChapterGap`.
pub fn calculate_chapter_gap(higher_chapter_number: f64, lower_chapter_number: f64) -> i32 {
    if higher_chapter_number < 0.0 || lower_chapter_number < 0.0 {
        return 0;
    }
    higher_chapter_number.floor() as i32 - lower_chapter_number.floor() as i32 - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(manga_title: &str, names: &[&str]) -> Vec<ChapterNumbering> {
        let chapters: Vec<ChapterInput> = names
            .iter()
            .map(|name| ChapterInput {
                name: name.to_string(),
                number: None,
                volume: None,
            })
            .collect();
        parse_chapter_numbers(manga_title, &chapters)
    }

    fn assert_numbers(manga_title: &str, expected: &[(&str, Option<&str>, Option<&str>)]) {
        let names: Vec<&str> = expected.iter().map(|(n, _, _)| *n).collect();
        let actual = numbers(manga_title, &names);
        let expected: Vec<ChapterNumbering> = expected
            .iter()
            .map(|(_, v, c)| ChapterNumbering {
                volume: v.map(str::to_string),
                chapter: c.map(str::to_string),
            })
            .collect();
        assert_eq!(actual, expected, "title: {manga_title}, names: {names:?}");
    }

    fn assert_no_title(expected: &[(&str, Option<&str>, Option<&str>)]) {
        assert_numbers("", expected);
    }

    // Every test below mirrors domain/src/test/java/tachiyomi/domain/chapter/service/ChapterRecognitionTest.kt

    #[test]
    fn basic_ch_prefix() {
        assert_numbers(
            "Mokushiroku Alice",
            &[(
                "Mokushiroku Alice Vol.1 Ch.4: Misrepresentation",
                Some("1"),
                Some("4"),
            )],
        );
        assert_numbers(
            "Mokushiroku Alice",
            &[(
                "Mokushiroku Alice Vol. 1 Ch. 4: Misrepresentation",
                Some("1"),
                Some("4"),
            )],
        );
    }

    #[test]
    fn basic_ch_prefix_decimals_and_letters() {
        assert_numbers(
            "Mokushiroku Alice",
            &[(
                "Mokushiroku Alice Vol.1 Ch.4.1: Misrepresentation",
                Some("1"),
                Some("4.1"),
            )],
        );
        assert_numbers(
            "Mokushiroku Alice",
            &[(
                "Mokushiroku Alice Vol.1 Ch.4.4: Misrepresentation",
                Some("1"),
                Some("4.4"),
            )],
        );
        assert_numbers(
            "Mokushiroku Alice",
            &[(
                "Mokushiroku Alice Vol.1 Ch.4.a: Misrepresentation",
                Some("1"),
                Some("4a"),
            )],
        );
        assert_numbers(
            "Mokushiroku Alice",
            &[(
                "Mokushiroku Alice Vol.1 Ch.4.b: Misrepresentation",
                Some("1"),
                Some("4b"),
            )],
        );
        assert_numbers(
            "Mokushiroku Alice",
            &[(
                "Mokushiroku Alice Vol.1 Ch.4.extra: Misrepresentation",
                Some("1"),
                Some("4.99"),
            )],
        );
    }

    #[test]
    fn name_containing_numbers() {
        assert_numbers(
            "Bleach",
            &[("Bleach 567 Down With Snowwhite", None, Some("567"))],
        );
        assert_numbers(
            "Bleach",
            &[("Bleach 567.1 Down With Snowwhite", None, Some("567.1"))],
        );
        assert_numbers(
            "Bleach",
            &[("Bleach 567.4 Down With Snowwhite", None, Some("567.4"))],
        );
        assert_numbers(
            "Bleach",
            &[("Bleach 567.a Down With Snowwhite", None, Some("567a"))],
        );
        assert_numbers(
            "Bleach",
            &[("Bleach 567.b Down With Snowwhite", None, Some("567b"))],
        );
        assert_numbers(
            "Bleach",
            &[("Bleach 567.extra Down With Snowwhite", None, Some("567.99"))],
        );
        assert_numbers("Solanin", &[("Solanin 028 Vol. 2", Some("2"), Some("28"))]);
        assert_numbers(
            "Solanin",
            &[("Solanin 028.1 Vol. 2", Some("2"), Some("28.1"))],
        );
        assert_numbers(
            "Solanin",
            &[("Solanin 028.4 Vol. 2", Some("2"), Some("28.4"))],
        );
        assert_numbers(
            "Solanin",
            &[("Solanin 028.a Vol. 2", Some("2"), Some("28a"))],
        );
        assert_numbers(
            "Solanin",
            &[("Solanin 028.b Vol. 2", Some("2"), Some("28b"))],
        );
        assert_numbers(
            "Solanin",
            &[("Solanin 028.extra Vol. 2", Some("2"), Some("28.99"))],
        );
    }

    #[test]
    fn extreme_cases() {
        assert_numbers(
            "Onepunch-Man",
            &[("Onepunch-Man Punch Ver002 028", None, Some("28"))],
        );
        assert_numbers(
            "Onepunch-Man",
            &[("Onepunch-Man Punch Ver002 028.1", None, Some("28.1"))],
        );
        assert_numbers(
            "Onepunch-Man",
            &[("Onepunch-Man Punch Ver002 028.4", None, Some("28.4"))],
        );
        assert_numbers(
            "Onepunch-Man",
            &[("Onepunch-Man Punch Ver002 028.a", None, Some("28a"))],
        );
        assert_numbers(
            "Onepunch-Man",
            &[("Onepunch-Man Punch Ver002 028.b", None, Some("28b"))],
        );
        assert_numbers(
            "Onepunch-Man",
            &[("Onepunch-Man Punch Ver002 028.extra", None, Some("28.99"))],
        );
        assert_numbers(
            "Onepunch-Man",
            &[(
                "Onepunch-Man Punch Ver002 086 : Creeping Darkness [3]",
                None,
                Some("86"),
            )],
        );
        assert_numbers("random", &[("Vol.1 Ch.5v.2: Alones", Some("1"), Some("5"))]);
    }

    #[test]
    fn numbers_in_titles_and_prefixes() {
        assert_numbers(
            "Ayame 14",
            &[("Ayame 14 1 - The summer of 14", None, Some("1"))],
        );
        assert_numbers(
            "Ayame 14",
            &[(
                "Vol.1 Ch.1: March 25 (First Day Cohabiting)",
                Some("1"),
                Some("1"),
            )],
        );
        assert_numbers(
            "random",
            &[(
                "Vol.001 Ch.003: Kaguya Doesn't Know Much",
                Some("1"),
                Some("3"),
            )],
        );
        assert_numbers(
            "Ansatsu Kyoushitsu",
            &[(
                "Ansatsu Kyoushitsu 011v002: Assembly Time",
                None,
                Some("11"),
            )],
        );
        assert_numbers(
            "Tokyo ESP",
            &[("Tokyo ESP 027: Part 002: Chapter 001", None, Some("27b"))],
        );
        assert_numbers(
            "One-punch Man",
            &[("Mag Version 195.5", None, Some("195.5"))],
        );
        assert_numbers("random", &[("Foo", None, None)]);
        assert_numbers("random", &[("Fairy Tail 404: 00:00", None, Some("404"))]);
        assert_numbers("random", &[("Asu No Yoichi 19a", None, Some("19a"))]);
    }

    #[test]
    fn extra_omake_special_and_volume_tags() {
        assert_numbers(
            "Fairy Tail",
            &[("Fairy Tail 404.extravol002", None, Some("404.99"))],
        );
        assert_numbers(
            "Fairy Tail",
            &[("Fairy Tail 404 extravol002", None, Some("404.99"))],
        );
        assert_numbers(
            "Fairy Tail",
            &[("Fairy Tail 404.omakevol002", None, Some("404.98"))],
        );
        assert_numbers(
            "Fairy Tail",
            &[("Fairy Tail 404 omakevol002", None, Some("404.98"))],
        );
        assert_numbers(
            "Fairy Tail",
            &[("Fairy Tail 404.specialvol002", None, Some("404.97"))],
        );
        assert_numbers(
            "Fairy Tail",
            &[("Fairy Tail 404 specialvol002", None, Some("404.97"))],
        );
    }

    #[test]
    fn commas_and_hyphens() {
        assert_numbers("One Piece", &[("One Piece 300,a", None, Some("300a"))]);
        assert_numbers(
            "One Piece",
            &[("One Piece Ch,123,extra", None, Some("123.99"))],
        );
        assert_numbers(
            "One Piece",
            &[(
                "One Piece the sunny, goes swimming 024,005",
                None,
                Some("24.005"),
            )],
        );
        assert_numbers("Solo Leveling", &[("ch 122-a", None, Some("122a"))]);
        assert_numbers(
            "Solo Leveling",
            &[("Solo Leveling Ch.123-extra", None, Some("123.99"))],
        );
        assert_numbers(
            "Solo Leveling",
            &[("Solo Leveling, 024-005", None, Some("24.005"))],
        );
        assert_numbers(
            "Solo Leveling",
            &[("Ch.191-200 Read Online", None, Some("191.2"))],
        );
    }

    #[test]
    fn seasons_and_ordinals() {
        assert_numbers(
            "D.I.C.E",
            &[("D.I.C.E[Season 001] Ep. 007", Some("1"), Some("7"))],
        );
        assert_numbers("The Gamer", &[("S3 - Chapter 20", Some("3"), Some("20"))]);
        assert_numbers("One Outs", &[("One Outs 001", None, Some("1"))]);
        let title = "The Sister of the Woods with a Thousand Young";
        assert_numbers(title, &[("The 1st Night", None, Some("1"))]);
        assert_numbers(title, &[("The 2nd Night", None, Some("2"))]);
        assert_numbers(title, &[("The 3rd Night", None, Some("3"))]);
        assert_numbers(title, &[("The 4th Night", None, Some("4"))]);
        assert_no_title(&[("Mob's 100", None, Some("100"))]);
    }

    #[test]
    fn parts_are_letters() {
        assert_no_title(&[("Chapter 1.5 Part I", None, Some("1.5a"))]);
        assert_no_title(&[("Chapter 1.5 Part II", None, Some("1.5b"))]);
        assert_no_title(&[("Chapter 12 Part 3", None, Some("12c"))]);
        assert_no_title(&[("Vol.2 Chapter 7 - Part IV", Some("2"), Some("7d"))]);
        assert_no_title(&[("Part 3", None, Some("3"))]);
        assert_no_title(&[("Vol-3 Chapter 2", Some("3"), Some("2"))]);
    }

    #[test]
    fn numbers_are_turned_into_doubles() {
        assert_eq!(to_double("12"), 12.0);
        assert_eq!(to_double("10.5"), 10.5);
        assert_eq!(to_double("19a"), 19.1);
        assert_eq!(to_double("19i"), 19.9);
        assert_eq!(to_double("1.5a"), 1.5);
        assert_eq!(to_double("-2"), -2.0);
        assert_eq!(from_double(10.5).as_deref(), Some("10.5"));
        assert_eq!(from_double(-1.0), None);
        assert_eq!(from_double(-2.0).as_deref(), Some("-2"));
    }

    #[test]
    fn volume_is_not_taken_as_the_chapter_number() {
        assert_numbers(
            "Mokushiroku Alice",
            &[("Mokushiroku Alice Vol.3", Some("3"), None)],
        );
        assert_numbers("Mokushiroku Alice", &[("Vol.3 12", Some("3"), Some("12"))]);
        assert_no_title(&[
            ("Vol.2 Ch.5", Some("2"), Some("5")),
            ("Ch.4", None, Some("4")),
            ("Vol.2 Ch.3", Some("2"), Some("3")),
        ]);
    }

    #[test]
    fn shared_numbers_are_ignored_unless_after_a_chapter_prefix() {
        assert_no_title(&[
            ("Group 2 Chapter 387", None, Some("387")),
            ("Group 2 Chapter 386", None, Some("386")),
            ("Group 2 Chapter 385", None, Some("385")),
        ]);
        assert_no_title(&[
            ("Chapter 5 Part 3", None, Some("5c")),
            ("Chapter 5 Part 2", None, Some("5b")),
            ("Chapter 5 Part 1", None, Some("5a")),
        ]);
    }

    #[test]
    fn chapters_without_a_number_fill_the_missing_whole_numbers() {
        assert_no_title(&[
            ("Chapter 4", None, Some("4")),
            ("The Return", None, Some("3")),
            ("Chapter 2", None, Some("2")),
        ]);
        assert_no_title(&[
            ("Chapter 5", None, Some("5")),
            ("Rain", None, Some("4")),
            ("Snow", None, Some("3")),
            ("Chapter 2", None, Some("2")),
        ]);
    }

    #[test]
    fn chapters_without_a_number_go_between_the_chapters_around_them() {
        assert_no_title(&[
            ("Chapter 11", None, Some("11")),
            ("Bonus: Beach Episode", None, Some("10.5")),
            ("Chapter 10", None, Some("10")),
        ]);
        assert_no_title(&[
            ("Chapter 13", None, Some("13")),
            ("Intermission", None, Some("10.5")),
            ("Chapter 10", None, Some("10")),
        ]);
        assert_no_title(&[
            ("Chapter 11", None, Some("11")),
            ("Rain", None, Some("10.6")),
            ("Snow", None, Some("10.5")),
            ("Chapter 10", None, Some("10")),
        ]);
        assert_no_title(&[
            ("Chapter 4", None, Some("4")),
            ("Side Story", None, Some("2.5")),
            ("Chapter 2", None, Some("2")),
        ]);
        assert_no_title(&[
            ("Chapter 3", None, Some("3")),
            ("Extra", None, Some("2.6")),
            ("Chapter 2.5", None, Some("2.5")),
        ]);
        assert_no_title(&[
            ("Chapter 3", None, Some("3")),
            ("Extra", None, Some("2.95")),
            ("Chapter 2.9", None, Some("2.9")),
        ]);
    }

    #[test]
    fn chapters_without_a_number_at_the_ends() {
        assert_no_title(&[
            ("Afterword", None, Some("100.5")),
            ("Chapter 100", None, Some("100")),
        ]);
        assert_no_title(&[
            ("Hiatus Announcement", None, None),
            ("Chapter 100", None, Some("100")),
        ]);
        assert_no_title(&[
            ("Chapter 1", None, Some("1")),
            ("Prologue", None, Some("0")),
        ]);
        assert_no_title(&[
            ("Chapter 1", None, Some("1")),
            ("Character Profiles", None, None),
        ]);
        assert_no_title(&[
            ("Vol.1 Ch.1", Some("1"), Some("1")),
            ("Prologue", Some("0"), Some("0")),
        ]);
        assert_no_title(&[
            ("Vol.1 Ch.1", Some("1"), Some("1")),
            ("Vol.2 Prologue", Some("2"), Some("0")),
        ]);
    }

    #[test]
    fn chapters_without_a_number_are_only_numbered_within_a_volume() {
        assert_no_title(&[
            ("Vol.1 Ch.3", Some("1"), Some("3")),
            ("Rain", None, Some("2")),
            ("Vol.1 Ch.1", Some("1"), Some("1")),
        ]);
        assert_no_title(&[
            ("Vol.2 Ch.3", Some("2"), Some("3")),
            ("Rain", None, None),
            ("Vol.1 Ch.1", Some("1"), Some("1")),
        ]);
        assert_no_title(&[
            ("Vol.2 Ch.3", Some("2"), Some("3")),
            ("Vol.2 Rain", Some("2"), None),
            ("Ch.1", None, Some("1")),
        ]);
        assert_no_title(&[
            ("Vol.2 Ch.3", Some("2"), Some("3")),
            ("Vol.1 Rain", Some("1"), None),
            ("Vol.2 Ch.1", Some("2"), Some("1")),
        ]);
        assert_no_title(&[
            ("Extra", None, Some("10.5")),
            ("Vol.2 Ch.10", Some("2"), Some("10")),
        ]);
        assert_no_title(&[
            ("Vol.2 Extra", Some("2"), Some("10.5")),
            ("Vol.2 Ch.10", Some("2"), Some("10")),
        ]);
        assert_no_title(&[
            ("Vol.3 Extra", Some("3"), None),
            ("Vol.2 Ch.10", Some("2"), Some("10")),
        ]);
    }

    #[test]
    fn numbers_from_the_source_are_kept() {
        let chapters = vec![
            ChapterInput {
                name: "Vol.1 Chapter 3".to_string(),
                number: Some("7".to_string()),
                volume: None,
            },
            ChapterInput {
                name: "Chapter 2".to_string(),
                number: None,
                volume: None,
            },
        ];
        assert_eq!(
            parse_chapter_numbers("", &chapters),
            vec![
                ChapterNumbering {
                    volume: Some("1".to_string()),
                    chapter: Some("7".to_string())
                },
                ChapterNumbering {
                    volume: None,
                    chapter: Some("2".to_string())
                },
            ]
        );
    }

    #[test]
    fn unusual_numbers_do_not_panic() {
        let endless = "9".repeat(400);
        let chapters: Vec<ChapterInput> = ["１", "１.５", "٣", "1é", "-", "", &endless]
            .iter()
            .map(|number| ChapterInput {
                name: format!("Vol.{number} Chapter {number}"),
                number: Some(number.to_string()),
                volume: Some(number.to_string()),
            })
            .collect();
        let numbering = parse_chapter_numbers("", &chapters);
        assert_eq!(numbering[0], ChapterNumbering { volume: None, chapter: None });
        assert_eq!(to_double("１"), -1.0);

        // A number too long for a double is shown as "inf", which has to survive the way back.
        let named = ChapterInput { name: format!("Chapter {endless}"), ..Default::default() };
        let numbering = parse_chapter_numbers("", &[named]);
        assert_eq!(numbering[0].chapter.as_deref().map(to_double), Some(-1.0));
        assert_eq!(missing_chapters_count(&[-2.0, 1e12]), i32::MAX - 1);
    }

    #[test]
    fn missing_chapters_count_and_gap() {
        assert_eq!(missing_chapters_count(&[1.0, 2.0, 4.0, 5.0, 8.0]), 3);
        assert_eq!(missing_chapters_count(&[-1.0, 3.0, 3.5]), 2);
        assert_eq!(missing_chapters_count(&[]), 0);
        assert_eq!(calculate_chapter_gap(10.5, 7.2), 2);
        assert_eq!(calculate_chapter_gap(-1.0, 7.0), 0);
    }
}
