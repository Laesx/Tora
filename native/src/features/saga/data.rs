//! Saga graphs for the board: from the media rows stored in the data folder's copy, or made up.
//!
//! The app's walk (`TrackerSyncService::saga`) asks the tracker for rows that are missing or old. This one
//! only follows what is stored: no request is ever sent. The graph itself is the engine's `build_saga`.

use std::collections::{HashMap, HashSet};

use tora_core::db::{AnimeEntry, Database};
use tora_core::sync::{build_saga, SagaGraph};
use tora_core::trackers::{MediaMetadata, MediaRelation, SeasonalAnime};

const WALKED: [&str; 8] =
    ["PREQUEL", "SEQUEL", "PARENT", "SIDE_STORY", "SUMMARY", "COMPILATION", "CONTAINS", "ALTERNATIVE"];
const MAX_NODES: usize = 120;

/// The saga of `root` from stored rows; `None` when its own row (with relations) isn't stored.
pub fn stored_saga(db: &Database, root: i64) -> Result<Option<SagaGraph>, String> {
    let mut rows: HashMap<i64, SeasonalAnime> = HashMap::new();
    // `true`: every story link is followed; `false`: only prequels and sequels (a spin-off's chain)
    let mut queued: HashMap<i64, bool> = HashMap::from([(root, true)]);
    let mut frontier = vec![root];
    while !frontier.is_empty() {
        for (id, (_, row)) in db.get_media_metadata_many(&frontier)? {
            rows.entry(id).or_insert(row);
        }
        let mut next = Vec::new();
        for id in &frontier {
            let Some(row) = rows.get(id) else { continue };
            let full = queued[id];
            for r in row.metadata.relations.iter().flatten().filter(|r| r.media_type == "ANIME") {
                let t = r.relation_type.as_str();
                let reach = match full {
                    true if WALKED.contains(&t) => true,
                    true if t == "SPIN_OFF" => false,
                    false if t == "PREQUEL" || t == "SEQUEL" => false,
                    _ => continue,
                };
                match queued.get(&r.id) {
                    Some(had) if *had >= reach => continue,
                    None if queued.len() >= MAX_NODES => continue,
                    _ => {}
                }
                queued.insert(r.id, reach);
                if !next.contains(&r.id) {
                    next.push(r.id);
                }
            }
        }
        frontier = next;
    }
    if rows.get(&root).is_none_or(|r| r.metadata.relations.is_none()) {
        return Ok(None);
    }
    Ok(Some(build_saga(root, &rows)))
}

/// A made-up saga of `n` anime from the list (real titles and covers, invented links), as big as the app
/// ever walks: a long main line with side stories, an alternative line, a spin-off series, loose links.
pub fn made_up_saga(entries: &[AnimeEntry], root: Option<i64>, n: usize) -> SagaGraph {
    let mut picked: Vec<&AnimeEntry> = Vec::new();
    let mut seen = HashSet::new();
    let first = root.and_then(|id| entries.iter().find(|e| e.id == id));
    for e in first.into_iter().chain(entries.iter().filter(|e| !e.cover_image.is_empty())) {
        if seen.insert(e.id) {
            picked.push(e);
        }
        if picked.len() == n {
            break;
        }
    }
    let n = picked.len();
    let mut links: Vec<(usize, &str, usize)> = Vec::new();
    // Shares of the board: 30 % main line, 10 % alternative line, 8 % spin-off series, the rest side anime
    let main = (n * 30 / 100).max(1);
    let alt = main + n * 10 / 100;
    let spin = alt + n * 8 / 100;
    let mut series = vec![false; n];
    for (from, to) in [(0, main), (main, alt), (alt, spin)] {
        for i in from..to.min(n) {
            series[i] = true;
            if i > from {
                links.push((i - 1, "SEQUEL", i));
            }
        }
    }
    if alt > main {
        links.push((0, "ALTERNATIVE", main));
    }
    if spin > alt {
        links.push((main / 2, "SPIN_OFF", alt));
    }
    for (k, i) in (spin..n).enumerate() {
        // Uneven columns: every fifth head gets most of them
        let head = if k % 3 == 0 { (k / 3 * 5) % main } else { (k * 7 + 3) % spin };
        links.push((head, ["SIDE_STORY", "SUMMARY", "SIDE_STORY", "SPIN_OFF"][k % 4], i));
        if k % 4 == 0 {
            links.push(((k * 11 + 1) % spin, "CHARACTER", i));
        }
    }
    let mut relations: HashMap<usize, Vec<MediaRelation>> = HashMap::new();
    for (a, kind, b) in links {
        let e = picked[b];
        relations.entry(a).or_default().push(MediaRelation {
            id: e.id,
            relation_type: kind.into(),
            media_type: "ANIME".into(),
            title_romaji: e.title_romaji.clone(),
            ..Default::default()
        });
    }
    let rows: HashMap<i64, SeasonalAnime> = picked
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mut entry = (*e).clone();
            entry.format = if series[i] { "TV" } else { ["OVA", "MOVIE", "SPECIAL"][i % 3] }.into();
            let popularity = Some(if i < main { 1_000_000 } else { 1_000 } - i as u32);
            let metadata = MediaMetadata { relations: Some(relations.remove(&i).unwrap_or_default()), ..Default::default() };
            (e.id, SeasonalAnime { entry, popularity, metadata })
        })
        .collect();
    build_saga(picked[0].id, &rows)
}
