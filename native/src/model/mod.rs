//! Tora's interface logic without the interface: what to show, in which order, in which words. No GPUI
//! here; every module is unit-tested. Ported from `src/lib` and `src/features` of the React app.

pub mod anime;
pub mod anime_page;
pub mod columns;
pub mod dates;
pub mod details;
pub mod edits;
pub mod episodes;
pub mod files;
pub mod filters;
pub mod format;
pub mod fuzzy;
pub mod history;
pub mod memory;
pub mod navigation;
pub mod playing;
pub mod releases;
pub mod rows;
pub mod samples;
pub mod schedule;
pub mod scores;
pub mod season_list;
pub mod seasons;
pub mod selection;
pub mod sort;
pub mod stats;
pub mod status;
pub mod titles;
pub mod torrents;
pub mod treemap;
pub mod undo;
pub mod watchlist;

#[cfg(test)]
pub mod test_entries;
