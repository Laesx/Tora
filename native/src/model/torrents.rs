//! Torrent searches, the query language as a form, and the lines of the releases board (port of
//! `src/lib/torrents.ts` and `src/features/torrents/`).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tora_core::torrents::board::{AnimeReleaseCard, BoardRelease, TorrentBoard};
use tora_core::torrents::query::{quote_value, Op, QueryRow};
use tora_core::torrents::traits::ReleaseTraits;
use tora_core::torrents::{BoardSource, DownloadRequest};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Part {
    #[default]
    Releases,
    Feeds,
    Rules,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Search {
    pub text: String,
    /// The anime it was started from: its card comes first
    pub anime: Option<i64>,
}

/// What the Torrents tab shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentsPage {
    pub part: Part,
    pub search: Option<Search>,
    /// Only these feeds; `None`: every one that is on
    pub feeds: Option<Vec<i64>>,
}

impl TorrentsPage {
    pub fn source(&self) -> BoardSource {
        match &self.search {
            Some(s) => BoardSource { search: Some(s.text.clone()), anime_id: s.anime, ..BoardSource::default() },
            None => BoardSource { feed_ids: self.feeds.clone(), ..BoardSource::default() },
        }
    }
}

/// "3rd Season", "Season 2", "S2", "Part 2", "Cour 2", "II" at the end of a title
static SEASON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)[\s:\-–]+(?:\d+(?:st|nd|rd|th)\s+(?:season|part|cour)|season\s+\d+|s\d{1,2}|(?:part|cour)\s+\d+|ii|iii|iv|v|vi|vii|viii|ix|x)\s*$",
    )
    .expect("a pattern")
});
/// The same before a subtitle: "Season 2: Arise from the Shadow"
static SEASON_AND_SUBTITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+(?:\d+(?:st|nd|rd|th)\s+season|season\s+\d+|s\d{1,2}|ii|iii|iv|v|vi|vii|viii|ix|x)\s*:.*$")
        .expect("a pattern")
});

/// Releases are named "S3", not "3rd Season", and a search matches every word: titles are searched without
/// it, and the matcher sorts what is found into the right season's card.
pub fn search_title(romaji: &str) -> String {
    let mut t = SEASON_AND_SUBTITLE.replace(romaji.trim(), "").into_owned();
    for _ in 0..3 {
        let next = SEASON.replace(&t, "").trim().to_string();
        if next == t || next.is_empty() {
            break;
        }
        t = next;
    }
    t.trim_end_matches(|c: char| c.is_whitespace() || ":-–".contains(c)).to_string()
}

// ---------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    Choice(&'static [(&'static str, &'static str)]),
}

pub struct FieldInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub example: &'static str,
}

const fn field(id: &'static str, label: &'static str, kind: Kind, example: &'static str) -> FieldInfo {
    FieldInfo { id, label, kind, example }
}

const YES_NO: Kind = Kind::Choice(&[("yes", "Yes"), ("no", "No")]);

/// What a rule can look at; the names are the engine's (`torrents/query.rs`).
pub const FIELDS: [FieldInfo; 22] = [
    field("group", "Release group", Kind::Text, "Judas"),
    field("res", "Resolution", Kind::Number, "1080p"),
    field(
        "codec",
        "Video codec",
        Kind::Choice(&[("hevc", "HEVC / x265"), ("avc", "AVC / x264"), ("av1", "AV1")]),
        "",
    ),
    field("bits", "Bit depth", Kind::Number, "10"),
    field(
        "audio",
        "Audio",
        Kind::Choice(&[
            ("aac", "AAC"),
            ("flac", "FLAC"),
            ("opus", "Opus"),
            ("ac3", "AC3"),
            ("eac3", "E-AC3 / DDP"),
            ("dts", "DTS"),
            ("dual", "Dual audio"),
        ]),
        "",
    ),
    field("source", "Source", Kind::Choice(&[("web", "WEB"), ("bd", "Blu-ray"), ("dvd", "DVD"), ("tv", "TV")]), ""),
    field("size", "Size", Kind::Number, "1.5GB"),
    field("seeds", "Seeders", Kind::Number, "5"),
    field("leech", "Leechers", Kind::Number, "0"),
    field("text", "Name contains", Kind::Text, "word or phrase"),
    field("title", "Name contains exactly", Kind::Text, "x265"),
    field("regex", "Name matches (regex)", Kind::Text, r"\bv2\b"),
    field("trusted", "Trusted uploader", YES_NO, ""),
    field("remake", "Remake", YES_NO, ""),
    field("batch", "Batch", YES_NO, ""),
    field(
        "status",
        "List status",
        Kind::Choice(&[
            ("watching", "Watching"),
            ("planning", "Planning"),
            ("completed", "Completed"),
            ("paused", "Paused"),
            ("dropped", "Dropped"),
            ("repeating", "Rewatching"),
            ("none", "Not in list"),
        ]),
        "",
    ),
    field("ep", "Episode", Kind::Number, "12"),
    field("new", "New episode", YES_NO, ""),
    field("ondisk", "Already on disk", YES_NO, ""),
    field("inlist", "In my list", YES_NO, ""),
    field("anime", "Anime title", Kind::Text, "Frieren"),
    field("feed", "Feed name", Kind::Text, "English"),
];

pub fn field_info(id: &str) -> &'static FieldInfo {
    FIELDS.iter().find(|f| f.id == id).unwrap_or(&FIELDS[9])
}

pub const OPS: [(Op, &str); 5] = [(Op::Is, "is"), (Op::Ge, "at least"), (Op::Gt, "over"), (Op::Le, "at most"), (Op::Lt, "under")];

fn sign(op: Op) -> &'static str {
    match op {
        Op::Is => ":",
        Op::Gt => ">",
        Op::Ge => ">=",
        Op::Lt => "<",
        Op::Le => "<=",
    }
}

/// The rows of the form as a query; those without a value don't count.
pub fn rows_to_query(rows: &[QueryRow], any: bool) -> String {
    let parts: Vec<_> = rows
        .iter()
        .filter(|r| !r.value.trim().is_empty())
        .map(|r| {
            let not = if r.negate { "-" } else { "" };
            let value = r.value.trim();
            match r.field.as_str() {
                "text" => format!("{not}{}", quote_value(value)),
                "regex" => format!("{not}/{}/", value.replace('/', r"\/")),
                field => {
                    let op = if field_info(field).kind == Kind::Number { r.op } else { Op::Is };
                    format!("{not}{field}{}{}", sign(op), quote_value(value))
                }
            }
        })
        .collect();
    parts.join(if any { " OR " } else { " " })
}

pub fn group_query(group: &str) -> String {
    format!("group:{}", quote_value(group))
}

/// The only release group a query asks for: `group:"A B"` → "A B".
pub fn only_group(query: &str) -> Option<String> {
    let q = tora_core::torrents::query::Query::parse(query).ok()?;
    let form = tora_core::torrents::query::ParsedQuery::from(&q);
    let [row] = form.rows.as_slice() else { return None };
    (row.field == "group" && !row.negate).then(|| row.value.clone())
}

/// A query in words: "Judas", "Release group is Judas, resolution at least 1080".
pub fn describe(query: &str) -> String {
    use tora_core::torrents::query::{ParsedQuery, Query};
    if let Some(group) = only_group(query) {
        return group;
    }
    let Ok(q) = Query::parse(query) else { return query.to_string() };
    let form = ParsedQuery::from(&q);
    let part = |r: &QueryRow| {
        let info = field_info(&r.field);
        let value = match info.kind {
            Kind::Choice(all) => all.iter().find(|(id, _)| *id == r.value).map_or(r.value.as_str(), |(_, label)| label),
            _ => &r.value,
        };
        let not = if r.negate { "not " } else { "" };
        match info.kind {
            _ if info.id == "text" || info.id == "title" || info.id == "regex" => format!("{not}“{value}”"),
            Kind::Number if r.op != Op::Is => {
                let op = OPS.iter().find(|(op, _)| *op == r.op).map_or("", |(_, label)| label);
                format!("{} {not}{op} {value}", info.label.to_lowercase())
            }
            Kind::Choice(all) if all.len() == 2 && all[0].0 == "yes" => {
                if (r.value == "yes") != r.negate { info.label.to_lowercase() } else { format!("not {}", info.label.to_lowercase()) }
            }
            _ => format!("{} {not}{value}", info.label.to_lowercase()),
        }
    };
    let mut text = form.rows.iter().map(part).collect::<Vec<_>>().join(if form.any { " or " } else { ", " });
    if let Some(first) = text.get(..1) {
        text = first.to_uppercase() + &text[1..];
    }
    text
}

// ---------------------------------------------------------------------------------------------------------

pub fn episode_label(t: &ReleaseTraits) -> String {
    match (t.episode, t.episode_end) {
        (Some(a), Some(b)) => format!("{a:02}–{b:02}"),
        (Some(a), None) => format!("Ep {a:02}"),
        _ if t.batch => "Batch".into(),
        _ => "–".into(),
    }
}

/// "5m", "3h", "2d"
pub fn age(unix: Option<i64>, now: i64) -> String {
    let Some(unix) = unix.filter(|t| *t > 0) else { return String::new() };
    let s = (now - unix).max(0) as f64;
    let whole = |unit: f64| (s / unit).round() as i64;
    match s as i64 {
        ..3600 => format!("{}m", whole(60.).max(1)),
        ..86_400 => format!("{}h", whole(3600.)),
        ..5_184_000 => format!("{}d", whole(86_400.)),
        _ => format!("{}mo", whole(2_592_000.)),
    }
}

pub fn request(r: &BoardRelease, card: &AnimeReleaseCard) -> DownloadRequest {
    DownloadRequest {
        key: r.key.clone(),
        title: r.title.clone(),
        torrent_url: r.torrent_url.clone(),
        magnet_url: r.magnet_url.clone(),
        anime_id: card.anime_id,
        parsed_title: r.parsed_title.clone(),
    }
}

/// Which releases are shown and ticked.
#[derive(Clone, Debug, Default)]
pub struct Choices {
    /// Those a filter hides too
    pub hidden: bool,
    /// Anime that aren't on the list too
    pub unknown: bool,
    /// What the user ticked or unticked; otherwise what Tora picks
    pub ticked: HashMap<String, bool>,
    /// Cards whose other releases are shown
    pub open: std::collections::HashSet<String>,
}

impl Choices {
    pub fn on(&self, r: &BoardRelease) -> bool {
        self.ticked.get(&r.key).copied().unwrap_or(r.selected)
    }

    fn sees(&self, r: &BoardRelease) -> bool {
        self.hidden || r.discarded_by.is_none()
    }

    pub fn releases<'a>(&'a self, card: &'a AnimeReleaseCard) -> impl Iterator<Item = &'a BoardRelease> {
        card.releases.iter().filter(|r| self.sees(r))
    }

    fn card(&self, card: &AnimeReleaseCard, focus: Option<i64>) -> bool {
        (card.anime_id.is_some() || self.unknown)
            && (focus.is_some() && card.anime_id == focus || self.releases(card).next().is_some())
    }

    /// The ticked ones among what is shown.
    pub fn picked<'a>(&'a self, board: &'a TorrentBoard) -> Vec<(&'a AnimeReleaseCard, &'a BoardRelease)> {
        board
            .cards
            .iter()
            .filter(|c| c.anime_id.is_some() || self.unknown)
            .flat_map(|c| self.releases(c).filter(|r| self.on(r)).map(move |r| (c, r)))
            .collect()
    }
}

/// A line of the board; the numbers are indices into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Card(usize),
    Release(usize, usize),
    /// "12 other releases", and how many
    Others(usize, usize),
    /// The anime that was searched for, without any
    Nothing(usize),
}

pub fn lines(board: &TorrentBoard, choices: &Choices, focus: Option<i64>) -> Vec<Line> {
    let mut lines = Vec::new();
    for (c, card) in board.cards.iter().enumerate().filter(|(_, card)| choices.card(card, focus)) {
        lines.push(Line::Card(c));
        let shown = card.releases.iter().enumerate().filter(|(_, r)| choices.sees(r));
        let (others, first): (Vec<_>, Vec<_>) = shown.partition(|(_, r)| r.outside_tier);
        if others.is_empty() && first.is_empty() {
            lines.push(Line::Nothing(c));
        }
        lines.extend(first.iter().map(|(r, _)| Line::Release(c, *r)));
        if !others.is_empty() {
            lines.push(Line::Others(c, others.len()));
            if choices.open.contains(&card.key) {
                lines.extend(others.iter().map(|(r, _)| Line::Release(c, *r)));
            }
        }
    }
    lines
}

// ---------------------------------------------------------------------------------------------------------

/// Characters shown as they are, as a browser's address bar does; saving encodes them again.
const SHOWN: &str = " \"<>`{}|\\^[]";

/// A saved feed address as a browser shows it: `…%7CJudas` → `…|Judas`. What has a meaning of its own when
/// encoded (`%26`, `%25`) stays, so saving the shown text gives the same address back.
pub fn display_url(url: &str) -> String {
    let bytes = url.as_bytes();
    let escape = |i: usize| -> Option<u8> {
        // The closing `%` of `%title%` starts no escape
        let closes = url.get(..i).is_some_and(|before| before.to_ascii_lowercase().ends_with("%title"));
        let hex = bytes.get(i + 1..i + 3).filter(|h| bytes[i] == b'%' && !closes && h.iter().all(u8::is_ascii_hexdigit))?;
        u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()
    };
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        let Some(first) = escape(i) else {
            let c = url[i..].chars().next().unwrap_or(' ');
            out.push(c);
            i += c.len_utf8();
            continue;
        };
        let length = match first {
            0..0x80 => 1,
            0xc2..0xe0 => 2,
            0xe0..0xf0 => 3,
            0xf0..0xf5 => 4,
            _ => 0,
        };
        let run: Option<Vec<u8>> = (0..length).map(|n| escape(i + n * 3)).collect();
        let decoded = run.and_then(|r| String::from_utf8(r).ok()).filter(|s| {
            !s.is_empty() && s.chars().all(|c| if c.is_ascii() { SHOWN.contains(c) } else { !c.is_control() })
        });
        match decoded {
            Some(text) => {
                out += &text;
                i += length * 3;
            }
            None => {
                out += &url[i..i + 3];
                i += 3;
            }
        }
    }
    out
}

pub const CATEGORIES: [(&str, &str); 6] = [
    ("1_2", "Anime, translated to English"),
    ("1_0", "All anime"),
    ("1_3", "Anime, other translations"),
    ("1_4", "Raw anime"),
    ("1_1", "Anime music videos"),
    ("0_0", "Everything"),
];

/// A Nyaa feed of `words`; for searches, where the anime's title goes in front of them.
pub fn nyaa_feed(words: &str, category: &str, filter: u8, search: bool) -> String {
    let base = format!("https://nyaa.si/?page=rss&c={category}&f={}", filter.min(2));
    // What means something in an address
    let words = words.trim().replace('%', "%25").replace('&', "%26").replace('#', "%23").replace('+', "%2B");
    match (search, words.is_empty()) {
        (true, true) => format!("{base}&q=%title%"),
        (true, false) => format!("{base}&q=%title% {words}"),
        (false, true) => base,
        (false, false) => format!("{base}&q={words}"),
    }
}

/// The item at `from` at the place `to`.
pub fn moved<T>(mut list: Vec<T>, from: usize, to: usize) -> Vec<T> {
    if from < list.len() && to < list.len() {
        let item = list.remove(from);
        list.insert(to, item);
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use tora_core::torrents::query::{ParsedQuery, Query};

    #[test]
    fn titles_are_searched_without_the_season() {
        for (title, wanted) in [
            ("Kusuriya no Hitorigoto 3rd Season", "Kusuriya no Hitorigoto"),
            ("Ore dake Level Up na Ken Season 2: Arise from the Shadow", "Ore dake Level Up na Ken"),
            ("Mushoku Tensei II: Isekai Ittara Honki Dasu", "Mushoku Tensei"),
            ("Shingeki no Kyojin: The Final Season Part 2", "Shingeki no Kyojin: The Final Season"),
            ("Overlord IV", "Overlord"),
            ("Mob Psycho 100", "Mob Psycho 100"),
            ("Tate no Yuusha S3 Part 2", "Tate no Yuusha"),
            ("X", "X"),
        ] {
            assert_eq!(search_title(title), wanted, "{title}");
        }
    }

    #[test]
    fn the_form_writes_what_the_engine_reads() {
        for text in [
            "group:Judas res>=1080 codec:hevc",
            "group:\"Erai raws\" OR trusted:yes",
            "-dub \"two words\" seeds>5",
            r"-/\bv2\b/",
            "size<1073741824",
        ] {
            let q = Query::parse(text).unwrap();
            let form = ParsedQuery::from(&q);
            assert_eq!(Query::parse(&rows_to_query(&form.rows, form.any)).unwrap(), q, "{text}");
        }
        // Every field exists in the engine, and its first choice or example is valid
        for f in &FIELDS {
            let value = match f.kind {
                Kind::Choice(all) => all[0].0,
                _ => f.example,
            };
            let row = QueryRow { field: f.id.into(), op: Op::Is, value: value.into(), negate: false };
            let text = rows_to_query(&[row], false);
            let form = ParsedQuery::from(&Query::parse(&text).unwrap_or_else(|e| panic!("{text}: {e}")));
            assert_eq!(form.rows[0].field, f.id);
        }
    }

    #[test]
    fn queries_in_words() {
        assert_eq!(describe("group:\"Erai raws\""), "Erai raws");
        assert_eq!(describe("group:Judas res>=1080 -trusted:yes"), "Release group Judas, resolution at least 1080, not trusted uploader");
        assert_eq!(describe("dub OR batch:yes"), "“dub” or batch");
        assert_eq!(only_group("-group:Judas"), None);
    }

    #[test]
    fn addresses_as_a_browser_shows_them() {
        let saved = "https://nyaa.si/?page=rss&q=%title%%201080p%7CJudas%26x%25&e=%E8%99%8E%FF";
        let shown = display_url(saved);
        assert_eq!(shown, "https://nyaa.si/?page=rss&q=%title% 1080p|Judas%26x%25&e=虎%FF");
        assert_eq!(tora_core::torrents::feed::normalize_url(&shown), saved);
        assert_eq!(display_url("https://a.b/?q=%title%20"), "https://a.b/?q=%title%20");
        assert!(nyaa_feed("1080p", "1_2", 9, true).ends_with("f=2&q=%title% 1080p"));
    }

    #[test]
    fn what_the_board_shows() {
        let release = |key: &str, selected, outside_tier, hidden: bool| BoardRelease {
            key: key.into(),
            selected,
            outside_tier,
            discarded_by: hidden.then(|| "a rule".into()),
            ..Default::default()
        };
        let card = |key: &str, anime_id, releases| AnimeReleaseCard { key: key.into(), anime_id, releases, ..Default::default() };
        let cards = vec![
            card("searched", Some(1), vec![]),
            card("known", Some(2), vec![release("a", true, false, false), release("b", false, true, false), release("c", false, false, true)]),
            card("only hidden", Some(3), vec![release("d", false, false, true)]),
            card("unknown", None, vec![release("e", true, false, false)]),
        ];
        let board = TorrentBoard { cards, ..Default::default() };
        let mut choices = Choices::default();
        let known = [Line::Card(1), Line::Release(1, 0), Line::Others(1, 1)];
        assert_eq!(lines(&board, &choices, None), known);
        assert_eq!(lines(&board, &choices, Some(1))[..2], [Line::Card(0), Line::Nothing(0)]);
        let picked = |choices: &Choices| choices.picked(&board).iter().map(|(_, r)| r.key.clone()).collect::<Vec<_>>();
        assert_eq!(picked(&choices), ["a"]);

        choices.open.insert("known".into());
        assert_eq!(lines(&board, &choices, None).last(), Some(&Line::Release(1, 1)));
        choices.unknown = true;
        choices.ticked = [("a".to_string(), false), ("b".to_string(), true)].into();
        assert_eq!(picked(&choices), ["b", "e"]);
        choices.hidden = true;
        assert!(lines(&board, &choices, None).contains(&Line::Card(2)));
    }

    #[test]
    fn small_things() {
        assert_eq!([60, 7200, 200_000, 9_000_000].map(|s| age(Some(10_000_000 - s), 10_000_000)), ["1m", "2h", "2d", "3mo"]);
        assert_eq!(moved(vec![1, 2, 3], 0, 2), [2, 3, 1]);
        let t = |episode, episode_end, batch| ReleaseTraits { episode, episode_end, batch, ..ReleaseTraits::default() };
        assert_eq!(episode_label(&t(Some(3), None, false)), "Ep 03");
        assert_eq!(episode_label(&t(Some(1), Some(12), true)), "01–12");
        assert_eq!(episode_label(&t(None, None, true)), "Batch");
    }
}
