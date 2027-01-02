//! Places boxes whose areas are values in a rectangle, as square as they can be (a "squarified" treemap).

/// A box, in parts of the whole rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tile {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The longer side over the shorter one, of the worst box of a row `side` long.
fn worst(row: &[f32], side: f32) -> f32 {
    let sum: f32 = row.iter().sum();
    let depth = sum / side;
    row.iter().map(|v| v / depth).map(|len| (len / depth).max(depth / len)).fold(0., f32::max)
}

/// A box for each value, in their order; largest first looks best. `aspect`: the rectangle's width over its height.
pub fn layout(values: &[u64], aspect: f32) -> Vec<Tile> {
    let total: u64 = values.iter().sum();
    let mut out = vec![Tile::default(); values.len()];
    if total == 0 {
        return out;
    }
    let areas: Vec<f32> = values.iter().map(|v| (*v as f64 / total as f64) as f32 * aspect).collect();
    let (mut x, mut y, mut w, mut h) = (0f32, 0f32, aspect, 1f32);
    let mut i = 0;
    while i < areas.len() {
        if areas[i] <= 0. {
            i += 1;
            continue;
        }
        // Along the shorter side, for as long as the boxes get squarer
        let side = w.min(h).max(1e-6);
        let mut end = i + 1;
        while end < areas.len() && areas[end] > 0. && worst(&areas[i..=end], side) <= worst(&areas[i..end], side) {
            end += 1;
        }
        let depth = areas[i..end].iter().sum::<f32>() / side;
        let mut along = 0.;
        for (tile, area) in out[i..end].iter_mut().zip(&areas[i..end]) {
            let len = area / depth;
            *tile = if w >= h {
                Tile { x: x / aspect, y: y + along, w: depth / aspect, h: len }
            } else {
                Tile { x: (x + along) / aspect, y, w: len / aspect, h: depth }
            };
            along += len;
        }
        if w >= h {
            (x, w) = (x + depth, w - depth);
        } else {
            (y, h) = (y + depth, h - depth);
        }
        i = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_are_the_values_and_fill_the_rectangle() {
        let values = [60, 30, 20, 9, 5, 1];
        let tiles = layout(&values, 2.5);
        for (tile, value) in tiles.iter().zip(values) {
            assert!((tile.w * tile.h - value as f32 / 125.).abs() < 1e-4, "{tile:?}");
            assert!(tile.x >= -1e-4 && tile.y >= -1e-4 && tile.x + tile.w < 1.0001 && tile.y + tile.h < 1.0001, "{tile:?}");
        }
        for (i, a) in tiles.iter().enumerate() {
            for b in &tiles[i + 1..] {
                let over = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x) > 1e-4 && (a.y + a.h).min(b.y + b.h) - a.y.max(b.y) > 1e-4;
                assert!(!over, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn boxes_are_near_squares() {
        for t in layout(&[6, 6, 4, 3, 2, 2, 1], 1.5) {
            let (w, h) = (t.w * 1.5, t.h);
            assert!((w / h).max(h / w) < 3., "{t:?}");
        }
    }

    #[test]
    fn nothing_has_no_box() {
        assert_eq!(layout(&[0, 0], 2.), vec![Tile::default(); 2]);
        assert_eq!(layout(&[5, 0], 2.)[1], Tile::default());
        assert!(layout(&[], 2.).is_empty());
    }
}
