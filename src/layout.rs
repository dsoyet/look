// Keep pixel rounding identical to gallery::thumbnails at 63fa898.
pub fn cell_rect([w, h]: [u32; 2], n: usize, i: usize) -> ([u32; 2], [u32; 2]) {
    let edge = |extent: u32, k: usize| (extent * k as u32 + n as u32 / 2) / n as u32;
    let (col, row) = (i % n, i / n % n);
    let (x, y) = (edge(w, col), edge(h, row));
    (
        [x, y],
        [(edge(w, col + 1) - x).max(1), (edge(h, row + 1) - y).max(1)],
    )
}

pub fn subcell(size: [u32; 2], count: usize, i: usize) -> ([u32; 2], [u32; 2]) {
    if count == 1 {
        return ([0, 0], size);
    }
    let (pos, mut extent) = cell_rect(size, 2, i);
    if count == 2 {
        extent[1] = size[1]
    }
    (pos, extent)
}
