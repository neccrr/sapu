//! Squarified treemap layout (Bruls, Huizing & van Wijk, 2000).
//!
//! Items are placed in rows along the shorter side of the remaining space;
//! an item joins the current row only if that keeps the row's worst aspect
//! ratio from getting worse. The result: tiles close to squares, which are
//! much easier to read and click than thin slices.

use crate::Node;

/// Where a tile goes. `x` and `y` are its top left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// One tile to draw: either a real child or everything too small to see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tile {
    /// Index into the folder's children, or `None` for "smaller items".
    pub child: Option<usize>,
    pub size: u64,
}

/// Pick children big enough to see, at most `max`, and lump the rest together.
/// Largest first, ready for [`squarify`].
pub fn tiles_for(node: &Node, max: usize) -> Vec<Tile> {
    let min = (node.size as f64 * 0.002) as u64;
    let mut tiles = Vec::new();
    let mut rest = 0u64;
    for (i, c) in node.children.iter().enumerate() {
        if c.size == 0 {
            continue;
        }
        if tiles.len() < max && c.size >= min {
            tiles.push(Tile { child: Some(i), size: c.size });
        } else {
            rest += c.size;
        }
    }
    if rest > 0 {
        tiles.push(Tile { child: None, size: rest });
    }
    tiles.sort_by_key(|t| std::cmp::Reverse(t.size));
    tiles
}

/// Lay out tiles from [`tiles_for`]. Returns one area per tile, in the same order.
pub fn layout(tiles: &[Tile], area: Area) -> Vec<Area> {
    let sizes: Vec<f64> = tiles.iter().map(|t| t.size as f64).collect();
    squarify(&sizes, area)
}

/// `values` must be positive and sorted largest-first.
/// Returns one area per value, in the same order.
pub fn squarify(values: &[f64], area: Area) -> Vec<Area> {
    let mut out = Vec::with_capacity(values.len());
    let total: f64 = values.iter().sum();
    let space = (area.w * area.h) as f64;
    if values.is_empty() || total <= 0.0 || area.w <= 0.0 || area.h <= 0.0 {
        return out;
    }
    let scale = space / total;
    let areas: Vec<f64> = values.iter().map(|v| v * scale).collect();

    let mut free = area;
    let mut i = 0;
    while i < areas.len() {
        let short = free.w.min(free.h) as f64;
        if short <= 0.0 {
            // No room left (float rounding): give the rest zero-size areas.
            out.extend(std::iter::repeat_n(Area { w: 0.0, h: 0.0, ..free }, areas.len() - i));
            break;
        }

        // Grow the row while the worst aspect ratio improves.
        let mut end = i + 1;
        let mut best = worst(&areas[i..end], short);
        while end < areas.len() {
            let w = worst(&areas[i..end + 1], short);
            if w > best {
                break;
            }
            best = w;
            end += 1;
        }

        let row = &areas[i..end];
        let row_sum: f64 = row.iter().sum();
        if free.w >= free.h {
            // Column on the left side.
            let col_w = (row_sum / free.h as f64) as f32;
            let mut y = free.y;
            for a in row {
                let h = (*a / col_w as f64) as f32;
                out.push(Area { x: free.x, y, w: col_w, h });
                y += h;
            }
            free.x += col_w;
            free.w -= col_w;
        } else {
            // Row along the top.
            let row_h = (row_sum / free.w as f64) as f32;
            let mut x = free.x;
            for a in row {
                let w = (*a / row_h as f64) as f32;
                out.push(Area { x, y: free.y, w, h: row_h });
                x += w;
            }
            free.y += row_h;
            free.h -= row_h;
        }
        i = end;
    }
    out
}

/// Worst aspect ratio in a row laid along a side of length `side`.
fn worst(row: &[f64], side: f64) -> f64 {
    let sum: f64 = row.iter().sum();
    let (max, min) = row.iter().fold((f64::MIN, f64::MAX), |(hi, lo), &v| (hi.max(v), lo.min(v)));
    let s2 = sum * sum;
    let w2 = side * side;
    (w2 * max / s2).max(s2 / (w2 * min))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_area_exactly() {
        let area = Area { x: 10.0, y: 20.0, w: 600.0, h: 400.0 };
        let vals = [6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0];
        let out = squarify(&vals, area);
        assert_eq!(out.len(), vals.len());
        let covered: f32 = out.iter().map(|r| r.w * r.h).sum();
        assert!((covered - area.w * area.h).abs() < 1.0);
        for r in &out {
            assert!(r.x >= area.x - 0.01 && r.y >= area.y - 0.01);
            assert!(r.x + r.w <= area.x + area.w + 0.01 && r.y + r.h <= area.y + area.h + 0.01);
        }
    }

    #[test]
    fn no_room_means_no_tiles() {
        assert!(squarify(&[1.0], Area { x: 0.0, y: 0.0, w: 0.0, h: 50.0 }).is_empty());
        assert!(squarify(&[1.0], Area { x: 0.0, y: 0.0, w: -4.0, h: -4.0 }).is_empty());
    }
}
