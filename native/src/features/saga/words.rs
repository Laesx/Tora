//! A saga's links in words: the labels of the cards, the headings of its lines, what the pointer shows.

use std::collections::{BTreeMap, HashMap};

use tora_core::sync::{SagaEdge, SagaGraph, SagaLinkKind};

use super::layout::edge_key;
use crate::model::details::relation_label;

/// What `self` is to the other side of a link that only the other side names.
fn inverse(relation: &str) -> Option<&'static str> {
    Some(match relation {
        "PREQUEL" => "SEQUEL",
        "SEQUEL" => "PREQUEL",
        "PARENT" => "SIDE_STORY",
        "SIDE_STORY" => "PARENT",
        "COMPILATION" => "CONTAINS",
        "CONTAINS" => "COMPILATION",
        "ALTERNATIVE" => "ALTERNATIVE",
        "CHARACTER" => "CHARACTER",
        "OTHER" => "OTHER",
        _ => return None,
    })
}

/// What the other anime is to `id`, whichever side named the link.
pub fn relation_type(edge: &SagaEdge, id: i64) -> Option<&str> {
    let (said, back) = if id == edge.a { (&edge.a_says, &edge.b_says) } else { (&edge.b_says, &edge.a_says) };
    said.as_deref().or_else(|| back.as_deref().and_then(inverse))
}

/// The same in words: "Sequel".
pub fn relation_of(edge: &SagaEdge, id: i64) -> String {
    match relation_type(edge, id) {
        Some(relation) => relation_label(relation),
        None => kind_label(edge.kind).to_string(),
    }
}

fn kind_label(kind: SagaLinkKind) -> &'static str {
    match kind {
        SagaLinkKind::Chain => "Prequel / sequel",
        SagaLinkKind::Parent => "Parent / side story",
        SagaLinkKind::Summary => "Summary / compilation",
        SagaLinkKind::Weak => "Spin-off / other",
        SagaLinkKind::Alternative => "Alternative version",
    }
}

/// Above a line of its own: how it relates to the line it hangs off, and to which anime there.
pub fn heading(graph: &SagaGraph, line: usize, title: impl Fn(i64) -> String) -> String {
    let Some(link) = &graph.lines[line].link else { return "Also in this saga".into() };
    let edge = graph.edges.iter().find(|e| edge_key(e.a, e.b) == edge_key(link.from, link.to));
    let how = match edge.and_then(|e| relation_type(e, link.to)) {
        Some("ALTERNATIVE") => "Alternative version of",
        Some("SIDE_STORY") => "Side story of",
        Some("SPIN_OFF") => "Spin-off of",
        Some("SUMMARY") => "Summary of",
        Some("COMPILATION") => "Compilation of",
        Some("CONTAINS") => "Part of",
        Some("PARENT") => "Parent story of",
        Some("PREQUEL") => "Prequel of",
        Some("SEQUEL") => "Sequel of",
        Some("CHARACTER") => "Shares characters with",
        _ => "Linked to",
    };
    format!("{how} {}", title(link.to))
}

/// The formats in a saga, the most common first.
pub fn formats(graph: &SagaGraph) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for n in &graph.nodes {
        *counts.entry(n.media.format.clone().unwrap_or_else(|| "UNKNOWN".into())).or_default() += 1;
    }
    let mut all: Vec<_> = counts.into_iter().collect();
    all.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    all
}

/// The anime each satellite hangs off.
pub fn heads(graph: &SagaGraph) -> HashMap<i64, i64> {
    let columns = graph.lines.iter().flat_map(|l| &l.columns);
    columns.flat_map(|col| col.satellites.iter().map(|s| (*s, col.head))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(a_says: Option<&str>, b_says: Option<&str>) -> SagaEdge {
        SagaEdge { a: 1, b: 2, a_says: a_says.map(Into::into), b_says: b_says.map(Into::into), kind: SagaLinkKind::Weak }
    }

    #[test]
    fn a_link_reads_from_either_side() {
        let both = edge(Some("SEQUEL"), Some("PREQUEL"));
        assert_eq!((relation_type(&both, 1), relation_type(&both, 2)), (Some("SEQUEL"), Some("PREQUEL")));
        let one = edge(Some("SIDE_STORY"), None);
        assert_eq!(relation_type(&one, 2), Some("PARENT"));
    }

    #[test]
    fn a_link_without_an_opposite_says_its_kind() {
        assert_eq!(relation_of(&edge(Some("SPIN_OFF"), None), 2), "Spin-off / other");
    }
}
