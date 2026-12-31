//! Port of `src/features/saga/layout.ts`: where every card and line of the saga board goes. Pure geometry
//! over the lines the engine ordered, in board units (pixels at 100 %). See the original for the rules.

use std::collections::{HashMap, HashSet};

use tora_core::sync::{SagaEdge, SagaGraph, SagaLinkKind, SagaNode};

pub const CARD_W: f32 = 224.;
pub const CARD_H: f32 = 88.;
pub const MORE_H: f32 = 26.;
const SAT_GAP: f32 = 10.;
const SAT_INDENT: f32 = 20.;
const COL_W: f32 = CARD_W + SAT_INDENT;
const COL_GAP: f32 = 48.;
const ROW_GAP: f32 = 64.;
const MARGIN: f32 = 48.;
const TURN_OUT: f32 = 24.;
const BLOCK_GAP: f32 = 56.;
const BLOCK_HEADER: f32 = 40.;
const MAX_SATELLITES: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    #[default]
    Story,
    Release,
}

#[derive(Clone, Copy, Debug)]
pub struct Card {
    pub id: i64,
    pub x: f32,
    pub y: f32,
    /// Position in the line, in the order shown (main anime only)
    pub badge: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
pub struct More {
    pub head: i64,
    pub x: f32,
    pub y: f32,
    pub count: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Snake,
    Comb,
    Link,
}

#[derive(Clone, Copy, Debug)]
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Quad([f32; 2], [f32; 2]),
    Cubic([f32; 2], [f32; 2], [f32; 2]),
}

#[derive(Clone, Debug)]
pub struct Path {
    pub segs: Vec<Seg>,
    /// `None`: the next one in order, with no prequel / sequel link between them
    pub kind: Option<SagaLinkKind>,
    pub role: Role,
    pub ids: (i64, i64),
}

pub struct Layout {
    pub cards: Vec<Card>,
    pub more: Vec<More>,
    pub paths: Vec<Path>,
    /// `(line, y)` of every line's heading but the main one's
    pub blocks: Vec<(usize, f32)>,
    /// `(x, y, year)`, in release order
    pub years: Vec<(f32, f32, u32)>,
    pub width: f32,
    pub height: f32,
}

pub fn edge_key(a: i64, b: i64) -> (i64, i64) {
    (a.min(b), a.max(b))
}

fn date_num(n: Option<&SagaNode>) -> u64 {
    let Some(n) = n else { return u64::MAX };
    let mut parts = n.start_date.as_deref().unwrap_or("").split('-').map(|p| p.parse::<u64>().unwrap_or(0));
    let year = parts.next().unwrap_or(0);
    if year > 0 {
        return year.min(9999) * 10_000 + parts.next().unwrap_or(0) * 100 + parts.next().unwrap_or(0);
    }
    n.media.year.map_or(u64::MAX, |y| u64::from(y.min(9999)) * 10_000)
}

struct Unit {
    head: i64,
    key: i64,
    satellites: Vec<i64>,
    hidden: usize,
    expandable: bool,
    height: f32,
}

fn units_of(
    graph: &SagaGraph,
    line: usize,
    order: Order,
    expanded: &HashSet<i64>,
    nodes: &HashMap<i64, &SagaNode>,
    visible: &impl Fn(i64) -> bool,
) -> Vec<Unit> {
    let mut units: Vec<Unit> = graph.lines[line]
        .columns
        .iter()
        .filter_map(|col| {
            // A hidden main anime leaves its place to the first one that hung off it
            let mut left = std::iter::once(col.head).chain(col.satellites.iter().copied()).filter(|id| visible(*id));
            let head = left.next()?;
            let all: Vec<i64> = left.collect();
            let expandable = all.len() > MAX_SATELLITES;
            let shown = if expanded.contains(&col.head) { all.len() } else { MAX_SATELLITES };
            let satellites: Vec<i64> = all.iter().copied().take(shown).collect();
            Some(Unit {
                head,
                key: col.head,
                hidden: all.len() - satellites.len(),
                expandable,
                height: CARD_H
                    + satellites.len() as f32 * (CARD_H + SAT_GAP)
                    + if expandable { SAT_GAP + MORE_H } else { 0. },
                satellites,
            })
        })
        .collect();
    if order == Order::Release {
        units.sort_by_key(|u| (date_num(nodes.get(&u.head).copied()), u.head));
    }
    units
}

fn row_heights(units: &[Unit], per_row: usize) -> Vec<f32> {
    units.chunks(per_row).map(|row| row.iter().map(|u| u.height).fold(0., f32::max)).collect()
}

fn board_width(per_row: usize) -> f32 {
    2. * MARGIN + per_row as f32 * COL_W + (per_row - 1) as f32 * COL_GAP
}

/// Bezier between the facing sides of two cards.
fn curve(a: &Card, b: &Card) -> Vec<Seg> {
    let (ax, ay) = (a.x + CARD_W / 2., a.y + CARD_H / 2.);
    let (bx, by) = (b.x + CARD_W / 2., b.y + CARD_H / 2.);
    if (bx - ax).abs() >= (by - ay).abs() {
        let dir = if bx > ax { 1. } else { -1. };
        let x1 = if dir > 0. { a.x + CARD_W } else { a.x };
        let x2 = if dir > 0. { b.x } else { b.x + CARD_W };
        let c = ((x2 - x1).abs() / 2.).max(36.) * dir;
        return vec![Seg::Move(x1, ay), Seg::Cubic([x1 + c, ay], [x2 - c, by], [x2, by])];
    }
    let dir = if by > ay { 1. } else { -1. };
    let y1 = if dir > 0. { a.y + CARD_H } else { a.y };
    let y2 = if dir > 0. { b.y } else { b.y + CARD_H };
    let c = ((y2 - y1).abs() / 2.).max(36.) * dir;
    vec![Seg::Move(ax, y1), Seg::Cubic([ax, y1 + c], [bx, y2 - c], [bx, y2])]
}

/// `visible`: anime to show; the one the saga was opened from always is.
pub fn layout(
    graph: &SagaGraph,
    order: Order,
    aspect: f32,
    expanded: &HashSet<i64>,
    visible: impl Fn(&SagaNode) -> bool,
) -> Layout {
    let nodes: HashMap<i64, &SagaNode> = graph.nodes.iter().map(|n| (n.media.id, n)).collect();
    let edges: HashMap<(i64, i64), &SagaEdge> = graph.edges.iter().map(|e| (edge_key(e.a, e.b), e)).collect();
    let visible = |id: i64| id == graph.root || nodes.get(&id).is_some_and(|n| visible(n));
    let lines: Vec<Vec<Unit>> =
        (0..graph.lines.len()).map(|i| units_of(graph, i, order, expanded, &nodes, &visible)).collect();
    let max_units = lines.iter().map(Vec::len).max().unwrap_or(1).max(1);

    // As many columns per row as makes the board's shape closest to the window's
    let target = aspect.max(0.2).ln();
    let mut per_row = 1;
    let mut best = f32::INFINITY;
    for k in 1..=max_units {
        let mut height = 2. * MARGIN;
        for (i, units) in lines.iter().filter(|u| !u.is_empty()).enumerate() {
            let rows = row_heights(units, k);
            height += rows.iter().sum::<f32>() + rows.len().saturating_sub(1) as f32 * ROW_GAP;
            height += if i > 0 { BLOCK_GAP + BLOCK_HEADER } else { 0. };
        }
        let score = ((board_width(k) / height.max(1.)).ln() - target).abs();
        if score < best - 1e-6 {
            best = score;
            per_row = k;
        }
    }

    let mut out = Layout {
        cards: vec![],
        more: vec![],
        paths: vec![],
        blocks: vec![],
        years: vec![],
        width: board_width(per_row),
        height: 0.,
    };
    let mut card_of: HashMap<i64, Card> = HashMap::new();
    let mut drawn: HashSet<(i64, i64)> = HashSet::new();
    let mut y = MARGIN;
    let mut first = true;
    for (index, units) in lines.iter().enumerate() {
        if units.is_empty() {
            continue;
        }
        if !first {
            y += BLOCK_GAP + BLOCK_HEADER;
            out.blocks.push((index, y - BLOCK_HEADER));
        }
        first = false;
        let mut heads: Vec<Card> = Vec::new();
        let mut last_year = None;
        for (r, row_h) in row_heights(units, per_row).into_iter().enumerate() {
            for (j, u) in units.iter().skip(r * per_row).take(per_row).enumerate() {
                let slot = if r % 2 == 0 { j } else { per_row - 1 - j };
                let x = MARGIN + slot as f32 * (COL_W + COL_GAP);
                let head = Card { id: u.head, x, y, badge: Some(r * per_row + j + 1) };
                out.cards.push(head);
                card_of.insert(head.id, head);
                heads.push(head);
                if order == Order::Release {
                    let n = date_num(nodes.get(&u.head).copied());
                    let year = (n != u64::MAX).then_some((n / 10_000) as u32);
                    if let Some(year) = year.filter(|y| Some(*y) != last_year) {
                        out.years.push((x, y - 20., year));
                        last_year = Some(year);
                    }
                }
                let mut sy = y + CARD_H + SAT_GAP;
                for &s in &u.satellites {
                    let card = Card { id: s, x: x + SAT_INDENT, y: sy, badge: None };
                    out.cards.push(card);
                    card_of.insert(s, card);
                    let anchor = if edges.contains_key(&edge_key(u.head, s)) {
                        u.head
                    } else {
                        u.satellites
                            .iter()
                            .copied()
                            .find(|o| *o != s && edges.contains_key(&edge_key(*o, s)))
                            .unwrap_or(u.head)
                    };
                    let edge = edges.get(&edge_key(anchor, s));
                    if edge.is_some() {
                        drawn.insert(edge_key(anchor, s));
                    }
                    out.paths.push(Path {
                        segs: vec![
                            Seg::Move(x + 9., y + CARD_H),
                            Seg::Line(x + 9., sy + CARD_H / 2.),
                            Seg::Line(x + SAT_INDENT, sy + CARD_H / 2.),
                        ],
                        kind: edge.map(|e| e.kind),
                        role: Role::Comb,
                        ids: (anchor, s),
                    });
                    sy += CARD_H + SAT_GAP;
                }
                if u.expandable {
                    out.more.push(More { head: u.key, x: x + SAT_INDENT, y: sy, count: u.hidden });
                }
            }
            y += row_h + ROW_GAP;
        }
        y -= ROW_GAP;

        // Snake: each column to the next, a U-turn outside the columns between rows
        for (i, pair) in heads.windows(2).enumerate() {
            let (a, b) = (&pair[0], &pair[1]);
            let chain = edges.get(&edge_key(a.id, b.id)).is_some_and(|e| e.kind == SagaLinkKind::Chain);
            if chain {
                drawn.insert(edge_key(a.id, b.id));
            }
            let (ay, by) = (a.y + CARD_H / 2., b.y + CARD_H / 2.);
            let segs = if (a.y - b.y).abs() < 1. {
                if a.x < b.x {
                    vec![Seg::Move(a.x + CARD_W, ay), Seg::Line(b.x, ay)]
                } else {
                    vec![Seg::Move(a.x, ay), Seg::Line(b.x + CARD_W, ay)]
                }
            } else {
                let right = (i / per_row) % 2 == 0;
                let out_x = if right { a.x + COL_W + TURN_OUT } else { a.x - TURN_OUT };
                let t = if right { 14. } else { -14. };
                vec![
                    Seg::Move(if right { a.x + CARD_W } else { a.x }, ay),
                    Seg::Line(out_x - t, ay),
                    Seg::Quad([out_x, ay], [out_x, ay + 14.]),
                    Seg::Line(out_x, by - 14.),
                    Seg::Quad([out_x, by], [out_x - t, by]),
                    Seg::Line(if right { b.x + CARD_W } else { b.x }, by),
                ]
            };
            out.paths.push(Path {
                segs,
                kind: chain.then_some(SagaLinkKind::Chain),
                role: Role::Snake,
                ids: (a.id, b.id),
            });
        }
    }

    // Every other link between two cards on the board
    for e in &graph.edges {
        let (Some(a), Some(b)) = (card_of.get(&e.a), card_of.get(&e.b)) else { continue };
        if !drawn.contains(&edge_key(e.a, e.b)) {
            out.paths.push(Path { segs: curve(a, b), kind: Some(e.kind), role: Role::Link, ids: (e.a, e.b) });
        }
    }
    out.height = y + MARGIN;
    out
}
