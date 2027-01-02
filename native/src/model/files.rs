//! The table of the library's files.

use tora_core::db::LocalEpisodeFile;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Which {
    #[default]
    All,
    /// They belong to an anime
    Known,
    Unknown,
}

/// What a search looks through. A line break between the parts: nothing typed matches across two of them.
pub fn words(f: &LocalEpisodeFile) -> String {
    let parts = [
        f.file_name.as_str(),
        &f.parsed_title,
        f.release_group.as_deref().unwrap_or(""),
        f.matched_anime_title.as_deref().unwrap_or(""),
    ];
    parts.join("\n").to_lowercase()
}

/// The files that have every typed word, in their order. `words` belongs to `files`.
pub fn shown(files: &[LocalEpisodeFile], words: &[String], text: &str, which: Which) -> Vec<usize> {
    let text = text.to_lowercase();
    let typed: Vec<&str> = text.split_whitespace().collect();
    let fits = |f: &LocalEpisodeFile| match which {
        Which::All => true,
        Which::Known => f.matched_anime_id.is_some(),
        Which::Unknown => f.matched_anime_id.is_none(),
    };
    let found = files.iter().zip(words).enumerate();
    found.filter(|(_, (f, words))| fits(f) && typed.iter().all(|t| words.contains(t))).map(|(i, _)| i).collect()
}

/// What decided whose file it is.
pub fn matched_by(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "alias" => "by a name you gave",
        "title" => "by its title",
        "folder" => "by its folder",
        "directory" => "by the folder's name",
        "fuzzy" => "by a similar title",
        "relation" => "by the anime relations",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, title: &str, anime: Option<i64>) -> LocalEpisodeFile {
        LocalEpisodeFile {
            id: 0,
            folder_id: 0,
            file_path: name.into(),
            file_name: name.into(),
            drive_root: String::new(),
            file_size: 0,
            modified_unix: 0,
            parsed_title: title.into(),
            normalized_title: String::new(),
            episode_number: None,
            anime_season: None,
            release_group: Some("Judas".into()),
            resolution: None,
            video_terms: Vec::new(),
            audio_terms: Vec::new(),
            checksum: None,
            matched_anime_id: anime,
            matched_anime_title: None,
            watched: false,
            parsed_episode: None,
            match_kind: None,
            extra_kind: None,
        }
    }

    #[test]
    fn every_word_counts() {
        let files = [file("Frieren - 01.mkv", "Frieren", Some(1)), file("Mystery 02.mkv", "Mystery", None)];
        let all: Vec<String> = files.iter().map(words).collect();
        assert_eq!(shown(&files, &all, "", Which::All), [0, 1]);
        assert_eq!(shown(&files, &all, "JUDAS 02", Which::All), [1]);
        assert_eq!(shown(&files, &all, "judas", Which::Known), [0]);
        assert!(shown(&files, &all, "mystery 01", Which::All).is_empty());
        assert_eq!(shown(&files, &all, "", Which::Unknown), [1]);
    }
}
