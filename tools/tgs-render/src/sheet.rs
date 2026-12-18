//! 采样帧拼图：棋盘格背景 + 间隔，便于肉眼检查透明区域与画面变化。

pub const GAP: u32 = 8;

pub fn make_sheet(tiles: &[Vec<u8>], tile: u32, cols: usize, gap: u32) -> (u32, u32, Vec<u8>) {
    let cols = cols.max(1);
    let rows = tiles.len().div_ceil(cols).max(1);
    let width = cols as u32 * tile + (cols as u32 + 1) * gap;
    let height = rows as u32 * tile + (rows as u32 + 1) * gap;
    let mut out = vec![0u8; width as usize * height as usize * 4];

    for y in 0..height {
        for x in 0..width {
            let light = ((x / 12) + (y / 12)) % 2 == 0;
            let color = if light { [58u8, 60, 66] } else { [44u8, 46, 52] };
            let base = ((y * width + x) * 4) as usize;
            out[base..base + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
        }
    }

    for (index, image) in tiles.iter().enumerate() {
        let col = index % cols;
        let row = index / cols;
        let origin_x = gap + col as u32 * (tile + gap);
        let origin_y = gap + row as u32 * (tile + gap);
        let expected = tile as usize * tile as usize * 4;
        if image.len() < expected {
            continue;
        }
        for y in 0..tile {
            for x in 0..tile {
                let source = ((y * tile + x) * 4) as usize;
                let alpha = image[source + 3] as u32;
                let inv = 255 - alpha;
                let target = (((origin_y + y) * width + origin_x + x) * 4) as usize;
                for channel in 0..3 {
                    out[target + channel] = ((image[source + channel] as u32 * alpha
                        + out[target + channel] as u32 * inv
                        + 127)
                        / 255) as u8;
                }
                out[target + 3] = 255;
            }
        }
    }
    (width, height, out)
}
