//! Fuzzy matcher shared by the list search and the command palette (port of `src/lib/fuzzy.ts`).
//!
//! Text is normalized once at index time (lowercase, diacritics stripped, punctuation collapsed to single
//! spaces). A record matches when either
//!  - the whole query with its spaces removed is an in-order subsequence of one title ("kusuriya3",
//!    "spyfam", "rezero"), or
//!  - every space-separated token matches some field, in any order ("season 2 kusuriya").
//!
//! Tokens of 1–2 characters only match as substrings (word starts score highest). Longer ones match as a
//! subsequence, scored fzf-style: bonuses for word starts and consecutive characters, penalties for gaps;
//! matches spread too far apart are rejected. A gap may skip letters inside a word, but a gap that crosses
//! a space must land on a word start ("spyfam" → "spy x family", but not "house" → "t(h)at dev(ou)r(s)
//! th(e)"). A per-record character mask rejects most records before any scoring.

use std::cell::RefCell;
use std::ops::Range;
use std::sync::LazyLock;

use icu_normalizer::DecomposingNormalizerBorrowed;
use regex::Regex;
use tora_core::db::AnimeEntry;

const SCORE_MATCH: f32 = 16.;
const GAP_START: f32 = -3.;
const GAP_EXTENSION: f32 = -1.;
const BONUS_BOUNDARY: f32 = 8.;
const BONUS_CONSECUTIVE: f32 = 4.;
const BONUS_FIRST_CHAR_MULTIPLIER: f32 = 2.;
const BONUS_FIELD_PREFIX: f32 = 6.;
const BONUS_WHOLE_WORD: f32 = 4.;
/// Matches spread wider than this (relative to the token) are noise
const MAX_SPREAD_PER_CHAR: usize = 4;
/// Shorter tokens only match as substrings
const FUZZY_MIN_TOKEN: usize = 3;
/// Matches only found in secondary fields (genres, studios, keywords) are scaled down
const META_WEIGHT: f32 = 0.4;

static MARKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{M}+").unwrap());

/// Lowercase without diacritics or width variants; punctuation kept.
pub fn fold(s: &str) -> String {
    let decomposed = DecomposingNormalizerBorrowed::new_nfkd().normalize(s);
    MARKS.replace_all(&decomposed, "").to_lowercase()
}

pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in fold(s).chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// `normalize`, with the byte range in `original` that each output character came from.
fn normalize_with_map(original: &str) -> (Vec<char>, Vec<Range<usize>>) {
    let (mut text, mut map) = (Vec::new(), Vec::new());
    for (at, ch) in original.char_indices() {
        let source = at..at + ch.len_utf8();
        for c in fold(ch.encode_utf8(&mut [0; 4])).chars() {
            if c.is_alphanumeric() {
                text.push(c);
                map.push(source.clone());
            } else if text.last().is_some_and(|l| *l != ' ') {
                text.push(' ');
                map.push(source.clone());
            }
        }
    }
    if text.last() == Some(&' ') {
        text.pop();
        map.pop();
    }
    (text, map)
}

/// Set of the a–z / 0–9 characters (digits share 6 bits; collisions only weaken the filter).
fn char_mask(s: &[char]) -> u32 {
    s.iter().fold(0, |mask, &c| match c {
        'a'..='z' => mask | 1 << (c as u32 - 'a' as u32),
        '0'..='9' => mask | 1 << (26 + (c as u32 - '0' as u32) % 6),
        _ => mask,
    })
}

fn is_boundary(text: &[char], i: usize) -> bool {
    i == 0 || text[i - 1] == ' '
}

/// Scores one alignment (`pos`: matched index of every token character, ascending).
fn score_alignment(token: &[char], text: &[char], pos: &[usize]) -> f32 {
    let mut score = 0.;
    let mut chunk_bonus = 0f32;
    for (k, &i) in pos.iter().enumerate() {
        score += SCORE_MATCH;
        let mut bonus = if is_boundary(text, i) { BONUS_BOUNDARY } else { 0. };
        if k > 0 && pos[k - 1] + 1 == i {
            bonus = bonus.max(chunk_bonus).max(BONUS_CONSECUTIVE);
        } else {
            chunk_bonus = bonus;
            if k > 0 {
                score += GAP_START + (i - pos[k - 1] - 2) as f32 * GAP_EXTENSION;
            }
        }
        if k == 0 {
            bonus *= BONUS_FIRST_CHAR_MULTIPLIER;
        }
        score += bonus;
    }
    let (start, end) = (pos[0], pos[pos.len() - 1]);
    if start == 0 {
        score += BONUS_FIELD_PREFIX;
    }
    if end - start + 1 == token.len() && is_boundary(text, start) && text.get(end + 1).is_none_or(|c| *c == ' ') {
        score += BONUS_WHOLE_WORD;
    }
    // Tie-break: shorter fields rank higher (at most 2 points)
    score - text.len().min(200) as f32 / 100.
}

const NONE: u32 = u32::MAX;

/// Rows of `align`'s table, kept between calls (index `p * text.len() + i`).
#[derive(Default)]
struct Scratch {
    end_at: Vec<u32>,
    next_at: Vec<u32>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::default();
}

fn find(text: &[char], token: &[char], from: usize) -> Option<usize> {
    (from..=text.len().checked_sub(token.len())?).find(|&i| text[i..].starts_with(token))
}

/// Best alignment of `token` in `text`. For every possible start the table finds the earliest end that
/// keeps to the gap rule (right to left, one row per token character); the best-scoring start within the
/// spread cap wins.
fn align(token: &[char], text: &[char], fuzzy: bool) -> Option<Vec<usize>> {
    let (n, len) = (token.len(), text.len());
    if n == 0 || n > len {
        return None;
    }
    // Substring: the first one at a word start, else the first one
    if let Some(first) = find(text, token, 0) {
        let mut at = Some(first);
        while let Some(i) = at.filter(|i| !is_boundary(text, *i)) {
            at = find(text, token, i + 1);
        }
        let start = at.unwrap_or(first);
        return Some((start..start + n).collect());
    }
    if !fuzzy {
        return None;
    }
    // Cheap reject: not even a plain subsequence
    let mut rest = token.iter().peekable();
    for c in text {
        if rest.peek() == Some(&c) {
            rest.next();
        }
    }
    if rest.next().is_some() {
        return None;
    }

    SCRATCH.with_borrow_mut(|Scratch { end_at, next_at }| {
        if end_at.len() < n * len {
            end_at.resize(n * len * 2, NONE);
            next_at.resize(n * len * 2, NONE);
        }
        for p in (0..n).rev() {
            let (row, next_row) = (p * len, (p + 1) * len);
            // Best continuation (earliest end) in the next row right of i: in i's word, or at any word start
            let (mut word_end, mut word_at, mut start_end, mut start_at) = (NONE, NONE, NONE, NONE);
            for i in (0..len).rev() {
                if text[i] == ' ' {
                    word_end = NONE;
                    end_at[row + i] = NONE;
                    continue;
                }
                let (mut end, mut at) = (NONE, NONE);
                if text[i] == token[p] {
                    if p == n - 1 {
                        end = i as u32;
                    } else if word_end != NONE && word_end <= start_end {
                        (end, at) = (word_end, word_at);
                    } else if start_end != NONE {
                        (end, at) = (start_end, start_at);
                    }
                }
                end_at[row + i] = end;
                next_at[row + i] = at;
                if p < n - 1 {
                    let next_end = end_at[next_row + i];
                    if next_end != NONE {
                        if next_end <= word_end {
                            (word_end, word_at) = (next_end, i as u32);
                        }
                        if is_boundary(text, i) && next_end <= start_end {
                            (start_end, start_at) = (next_end, i as u32);
                        }
                    }
                }
            }
        }
        let mut best: Option<(f32, Vec<usize>)> = None;
        for s in 0..len {
            let end = end_at[s];
            if end == NONE || end as usize - s + 1 > n * MAX_SPREAD_PER_CHAR {
                continue;
            }
            let mut pos = Vec::with_capacity(n);
            pos.push(s);
            for p in 0..n - 1 {
                pos.push(next_at[p * len + pos[p]] as usize);
            }
            let score = score_alignment(token, text, &pos);
            if best.as_ref().is_none_or(|(b, _)| score > *b) {
                best = Some((score, pos));
            }
        }
        best.map(|(_, pos)| pos)
    })
}

fn score_field(token: &[char], text: &[char], fuzzy: bool) -> Option<f32> {
    align(token, text, fuzzy).map(|pos| score_alignment(token, text, &pos))
}

pub struct Query {
    tokens: Vec<Vec<char>>,
    mask: u32,
    /// The whole normalized query, for the phrase bonus
    phrase: Vec<char>,
    /// The query without spaces, matched as one subsequence (queries of several tokens)
    compact: Option<Vec<char>>,
}

impl Query {
    pub fn new(query: &str) -> Self {
        let phrase: Vec<char> = normalize(query).chars().collect();
        let tokens: Vec<Vec<char>> =
            phrase.split(|c| *c == ' ').filter(|t| !t.is_empty()).map(<[char]>::to_vec).collect();
        let compact = (tokens.len() > 1).then(|| tokens.concat());
        Self { mask: char_mask(&phrase), tokens, phrase, compact }
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }
}

/// The searchable text of one thing: titles / labels first, then secondary fields (genres, keywords).
#[derive(Clone)]
pub struct Record {
    fields: Vec<Vec<char>>,
    primary: usize,
    mask: u32,
}

impl Record {
    pub fn new<'a>(primary: impl IntoIterator<Item = &'a str>, secondary: impl IntoIterator<Item = &'a str>) -> Self {
        let mut fields: Vec<Vec<char>> = Vec::new();
        let mut add = |values: &mut dyn Iterator<Item = &'a str>| {
            for value in values {
                let field: Vec<char> = normalize(value).chars().collect();
                if !field.is_empty() && !fields.contains(&field) {
                    fields.push(field);
                }
            }
            fields.len()
        };
        let primary = add(&mut primary.into_iter());
        add(&mut secondary.into_iter());
        let mask = fields.iter().fold(0, |m, f| m | char_mask(f));
        Self { fields, primary, mask }
    }

    pub fn anime(a: &AnimeEntry) -> Self {
        let titles = [Some(a.title_romaji.as_str()), a.title_english.as_deref(), a.title_native.as_deref()];
        Self::new(
            titles.into_iter().flatten().chain(a.synonyms.iter().map(String::as_str)),
            a.genres.iter().chain(&a.studios).map(String::as_str),
        )
    }

    /// How well the query matches; `None` when it doesn't.
    pub fn score(&self, q: &Query) -> Option<f32> {
        if q.is_empty() || self.mask & q.mask != q.mask {
            return None;
        }
        let (titles, meta) = self.fields.split_at(self.primary);
        let best = |token: &[char], fields: &[Vec<char>], fuzzy: bool| {
            fields.iter().filter_map(|f| score_field(token, f, fuzzy)).reduce(f32::max)
        };
        // The whole query as one subsequence of a title ("kusuriya3")
        let compact =
            q.compact.as_ref().filter(|c| c.len() >= FUZZY_MIN_TOKEN).and_then(|c| best(c, titles, true));
        // Every token somewhere, in any order ("season 2 kusuriya")
        let tokens: Option<f32> = q
            .tokens
            .iter()
            .map(|t| best(t, titles, t.len() >= FUZZY_MIN_TOKEN).or_else(|| Some(best(t, meta, false)? * META_WEIGHT)))
            .sum();
        let tokens = tokens.map(|total| {
            let phrase = q.tokens.len() > 1 && titles.iter().any(|f| find(f, &q.phrase, 0).is_some());
            total + if phrase { BONUS_BOUNDARY * q.tokens.len() as f32 } else { 0. }
        });
        match (compact, tokens) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }
}

/// Indexes of the matching records with their scores, best first (index order on equal scores).
pub fn search<'a>(records: impl IntoIterator<Item = &'a Record>, q: &Query) -> Vec<(usize, f32)> {
    let mut hits: Vec<(usize, f32)> =
        records.into_iter().enumerate().filter_map(|(i, r)| Some((i, r.score(q)?))).collect();
    hits.sort_by(|a, b| b.1.total_cmp(&a.1));
    hits
}

/// Byte ranges of `original` matched by the query (to embolden), merged and sorted. For the rows on screen only.
pub fn match_ranges(q: &Query, original: &str) -> Vec<Range<usize>> {
    if q.is_empty() || original.is_empty() {
        return Vec::new();
    }
    let (text, map) = normalize_with_map(original);
    let is_fuzzy = |t: &[char]| t.len() >= FUZZY_MIN_TOKEN;
    let tokens: Vec<_> = q.tokens.iter().map(|t| align(t, &text, is_fuzzy(t))).collect();
    // The same two ways a record can match: all the tokens, else the query as one word
    let compact = q.compact.as_ref().filter(|_| tokens.iter().any(Option::is_none));
    let hits = match compact.and_then(|c| align(c, &text, is_fuzzy(c))) {
        Some(pos) => vec![Some(pos)],
        None => tokens,
    };
    let mut ranges: Vec<Range<usize>> = hits.into_iter().flatten().flatten().map(|i| map[i].clone()).collect();
    ranges.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matches(query: &str, title: &str) -> bool {
        Record::new([title], []).score(&Query::new(query)).is_some()
    }

    fn best<'a>(query: &str, titles: &[&'a str]) -> Option<&'a str> {
        let records: Vec<Record> = titles.iter().map(|t| Record::new([*t], [])).collect();
        search(&records, &Query::new(query)).first().map(|(i, _)| titles[*i])
    }

    #[test]
    fn text_is_folded() {
        assert_eq!(normalize("  Pokémon: Ｓｅａｓｏｎ-2!! "), "pokemon season 2");
        assert_eq!(normalize("ガンダム"), normalize("カンタム"));
        assert_eq!(normalize("★☆"), "");
    }

    #[test]
    fn a_query_is_a_subsequence_or_tokens_in_any_order() {
        for (query, title) in [
            ("spyfam", "SPY x FAMILY"),
            ("rezero", "Re:ZERO -Starting Life in Another World-"),
            ("kusuriya3", "Kusuriya no Hitorigoto Season 3"),
            ("season 2 kusuriya", "Kusuriya no Hitorigoto Season 2"),
            ("pokemon", "Pokémon"),
        ] {
            assert!(matches(query, title), "{query} in {title}");
        }
        assert!(!matches("naruto", "Bleach"));
        assert!(!matches("", "Bleach"));
    }

    #[test]
    fn a_gap_over_a_space_lands_on_a_word_start() {
        assert!(!matches("house", "that devours the"));
        assert!(matches("devthe", "that devours the"));
    }

    #[test]
    fn short_tokens_only_match_as_substrings() {
        assert!(matches("on", "One Piece"));
        assert!(!matches("oe", "One Piece"));
    }

    #[test]
    fn exact_words_and_prefixes_rank_first() {
        assert_eq!(best("one", &["Boonies", "Prisoner One", "One Piece"]), Some("One Piece"));
        assert_eq!(best("fate zero", &["Zero no Fate", "Fate/Zero"]), Some("Fate/Zero"));
        // Equal scores keep the given order
        let records = [Record::new(["Same"], []), Record::new(["Same"], [])];
        let hits: Vec<usize> = search(&records, &Query::new("same")).iter().map(|h| h.0).collect();
        assert_eq!(hits, [0, 1]);
    }

    #[test]
    fn genres_match_below_titles() {
        let records = [Record::new(["Bleach"], ["Drama"]), Record::new(["Drama Queen"], [])];
        let hits: Vec<usize> = search(&records, &Query::new("drama")).iter().map(|h| h.0).collect();
        assert_eq!(hits, [1, 0]);
        // Never fuzzily
        assert!(Record::new(["Bleach"], ["Drama"]).score(&Query::new("drma")).is_none());
    }

    #[test]
    fn matched_ranges_are_bytes_of_the_original() {
        let bold = |query: &str, title: &str| -> Vec<String> {
            match_ranges(&Query::new(query), title).into_iter().map(|r| title[r].to_string()).collect()
        };
        assert_eq!(bold("spyfam", "SPY x FAMILY"), ["SPY", "FAM"]);
        assert_eq!(bold("mon", "Pokémon"), ["mon"]);
        assert_eq!(bold("pokemon", "Pokémon!"), ["Pokémon"]);
        assert_eq!(bold("zero fate", "Fate/Zero"), ["Fate", "Zero"]);
        assert!(bold("x", "Bleach").is_empty());
    }
}
