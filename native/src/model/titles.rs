//! Which title is shown (port of `src/contexts/titles.ts`). Torrent searches always use Romaji.

use tora_core::db::AnimeEntry;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TitleLanguage {
    #[default]
    Romaji,
    English,
    Native,
}

impl TitleLanguage {
    pub const ALL: [Self; 3] = [Self::Romaji, Self::English, Self::Native];

    /// As stored in `AppSettings.title_language`
    pub fn id(self) -> &'static str {
        ["romaji", "english", "native"][self as usize]
    }

    pub fn label(self) -> &'static str {
        ["Romaji", "English", "Native"][self as usize]
    }

    pub fn parse(id: &str) -> Self {
        Self::ALL.into_iter().find(|l| l.id() == id).unwrap_or_default()
    }

    /// The title in this language, or Romaji when there is none.
    pub fn title(self, a: &AnimeEntry) -> &str {
        self.pick(&a.title_romaji, a.title_english.as_deref(), a.title_native.as_deref())
    }

    pub fn pick<'a>(self, romaji: &'a str, english: Option<&'a str>, native: Option<&'a str>) -> &'a str {
        let own = match self {
            Self::Romaji => None,
            Self::English => english,
            Self::Native => native,
        };
        own.map(str::trim).filter(|t| !t.is_empty()).unwrap_or(romaji)
    }

    /// The other titles, for subtitles.
    pub fn others(self, a: &AnimeEntry) -> Vec<&str> {
        let shown = self.title(a);
        let mut out: Vec<&str> = Vec::new();
        for t in [Some(a.title_romaji.as_str()), a.title_english.as_deref(), a.title_native.as_deref()] {
            let t = t.map_or("", str::trim);
            if !t.is_empty() && t != shown && !out.contains(&t) {
                out.push(t);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_entries::entry;

    #[test]
    fn a_missing_title_falls_back_to_romaji() {
        let mut a = entry(1, "Sousou no Frieren");
        a.title_english = Some("  ".into());
        a.title_native = Some("葬送のフリーレン".into());
        assert_eq!(TitleLanguage::English.title(&a), "Sousou no Frieren");
        assert_eq!(TitleLanguage::Native.title(&a), "葬送のフリーレン");
        assert_eq!(TitleLanguage::Native.others(&a), ["Sousou no Frieren"]);
        assert_eq!(TitleLanguage::parse("klingon"), TitleLanguage::Romaji);
    }
}
