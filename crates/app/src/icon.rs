//! Draws the tray icon in code: a battery whose fill shows the lowest bud.

pub const SIZE: u32 = 32;

/// RGBA pixels for a `SIZE`×`SIZE` icon. `None` draws an empty grey battery.
pub fn battery_rgba(percent: Option<u8>) -> Vec<u8> {
    let s = SIZE as i32;
    let mut px = vec![0u8; (SIZE * SIZE * 4) as usize];

    let outline = [230, 230, 230, 255];
    let fill = match percent {
        None => [120, 120, 120, 255],
        Some(p) if p <= 20 => [230, 60, 50, 255],
        Some(p) if p <= 50 => [240, 170, 40, 255],
        Some(_) => [70, 200, 90, 255],
    };

    // Body: x 4..=25, y 8..=23. Terminal nub: x 26..=28, y 13..=18.
    let (x0, x1, y0, y1) = (4, 25, 8, 23);
    let inner_w = (x1 - x0 - 3) as f32;
    let filled = (inner_w * f32::from(percent.unwrap_or(0).min(100)) / 100.0).round() as i32;

    for y in 0..s {
        for x in 0..s {
            let border = (x == x0 || x == x1 || x == x0 + 1 || x == x1 - 1) && (y0..=y1).contains(&y)
                || (y == y0 || y == y1 || y == y0 + 1 || y == y1 - 1) && (x0..=x1).contains(&x);
            let nub = (26..=28).contains(&x) && (13..=18).contains(&y);
            let inside = x >= x0 + 3 && x < x0 + 3 + filled && y >= y0 + 3 && y <= y1 - 3;
            let color = if border || nub {
                Some(outline)
            } else if inside {
                Some(fill)
            } else {
                None
            };
            if let Some(c) = color {
                let i = ((y * s + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&c);
            }
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_right_size_and_fills_more_when_fuller() {
        let count = |v: &[u8]| v.chunks(4).filter(|p| p[3] != 0).count();
        let empty = battery_rgba(Some(0));
        let full = battery_rgba(Some(100));
        assert_eq!(empty.len(), (SIZE * SIZE * 4) as usize);
        assert!(count(&full) > count(&empty));
    }
}
