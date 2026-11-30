//! Server-side rendering of strokes for the vision Reader and the Guardian:
//! the drawing as drawn, and an overlay with every stroke in its own colour
//! and numbered with its stroke id.

use ink_geom::{bbox_all, Stroke};
use tiny_skia::{Color, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke as Pen, Transform};

pub const SIZE: u32 = 512;

const INK_RGB: [(u8, u8, u8); 5] = [(43, 42, 46), (200, 55, 45), (47, 99, 184), (47, 143, 78), (180, 186, 196)];
const OVERLAY: [(u8, u8, u8); 10] = [
    (230, 25, 75),
    (60, 180, 75),
    (0, 130, 200),
    (245, 130, 48),
    (145, 30, 180),
    (70, 200, 200),
    (240, 50, 230),
    (150, 120, 20),
    (0, 0, 128),
    (128, 0, 0),
];

struct Fit {
    s: f32,
    ox: f32,
    oy: f32,
}

impl Fit {
    fn new(strokes: &[Stroke]) -> Fit {
        let (min, max) = bbox_all(strokes);
        let w = (max.x - min.x).max(1) as f32;
        let h = (max.y - min.y).max(1) as f32;
        let margin = 48.0;
        let s = ((SIZE as f32 - 2.0 * margin) / w.max(h)).min(4.0);
        Fit { s, ox: (SIZE as f32 - w * s) / 2.0 - min.x as f32 * s, oy: (SIZE as f32 - h * s) / 2.0 - min.y as f32 * s }
    }
    fn p(&self, x: i16, y: i16) -> (f32, f32) {
        (x as f32 * self.s + self.ox, y as f32 * self.s + self.oy)
    }
}

fn pen(width: f32) -> Pen {
    Pen { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }
}

fn paint(r: u8, g: u8, b: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(r, g, b, 255);
    p.anti_alias = true;
    p
}

fn stroke_path(fit: &Fit, s: &Stroke) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    let (x0, y0) = fit.p(s.pts[0].x, s.pts[0].y);
    pb.move_to(x0, y0);
    if s.pts.len() == 1 {
        pb.line_to(x0 + 0.5, y0);
    }
    for p in &s.pts[1..] {
        let (x, y) = fit.p(p.x, p.y);
        pb.line_to(x, y);
    }
    pb.finish()
}

/// The drawing as the player drew it, inks in their colours, on white.
pub fn drawing_png(strokes: &[Stroke]) -> Vec<u8> {
    let mut pm = Pixmap::new(SIZE, SIZE).unwrap();
    pm.fill(Color::WHITE);
    let fit = Fit::new(strokes);
    for s in strokes {
        let (r, g, b) = INK_RGB[s.ink as usize];
        if let Some(path) = stroke_path(&fit, s) {
            pm.stroke_path(&path, &paint(r, g, b), &pen(6.0), Transform::identity(), None);
        }
    }
    pm.encode_png().expect("png encode")
}

/// Every stroke in its own colour, labelled with its id at its start point.
pub fn overlay_png(strokes: &[Stroke]) -> Vec<u8> {
    let mut pm = Pixmap::new(SIZE, SIZE).unwrap();
    pm.fill(Color::WHITE);
    let fit = Fit::new(strokes);
    for (i, s) in strokes.iter().enumerate() {
        let (r, g, b) = OVERLAY[i % OVERLAY.len()];
        if let Some(path) = stroke_path(&fit, s) {
            pm.stroke_path(&path, &paint(r, g, b), &pen(5.0), Transform::identity(), None);
        }
    }
    for (i, s) in strokes.iter().enumerate() {
        let (r, g, b) = OVERLAY[i % OVERLAY.len()];
        let (x, y) = fit.p(s.pts[0].x, s.pts[0].y);
        draw_number(&mut pm, i, x + 6.0, y - 26.0, (r, g, b));
    }
    pm.encode_png().expect("png encode")
}

/// Seven-segment digits: no font needed, legible to a vision model.
fn draw_number(pm: &mut Pixmap, n: usize, x: f32, y: f32, rgb: (u8, u8, u8)) {
    const SEG: [u8; 10] = [0b0111111, 0b0000110, 0b1011011, 0b1001111, 0b1100110, 0b1101101, 0b1111101, 0b0000111, 0b1111111, 0b1101111];
    let digits: Vec<usize> = n.to_string().bytes().map(|b| (b - b'0') as usize).collect();
    let (w, h) = (10.0f32, 18.0f32);
    let x = x.clamp(2.0, SIZE as f32 - 14.0 * digits.len() as f32 - 2.0);
    let y = y.clamp(2.0, SIZE as f32 - h - 2.0);
    for (k, d) in digits.iter().enumerate() {
        let dx = x + k as f32 * (w + 5.0);
        let segs = [
            ((0.0, 0.0), (w, 0.0)),
            ((w, 0.0), (w, h / 2.0)),
            ((w, h / 2.0), (w, h)),
            ((0.0, h), (w, h)),
            ((0.0, h / 2.0), (0.0, h)),
            ((0.0, 0.0), (0.0, h / 2.0)),
            ((0.0, h / 2.0), (w, h / 2.0)),
        ];
        for (bit, ((ax, ay), (bx, by))) in segs.iter().enumerate() {
            if SEG[*d] & (1 << bit) == 0 {
                continue;
            }
            let mut pb = PathBuilder::new();
            pb.move_to(dx + ax, y + ay);
            pb.line_to(dx + bx, y + by);
            if let Some(p) = pb.finish() {
                pm.stroke_path(&p, &paint(255, 255, 255), &pen(6.0), Transform::identity(), None);
                pm.stroke_path(&p, &paint(rgb.0, rgb.1, rgb.2), &pen(2.6), Transform::identity(), None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_reader::samples::quadruped;

    #[test]
    fn renders_pngs() {
        let s = quadruped(ink_geom::Ink::Graphite, 1000, 1000);
        for png in [drawing_png(&s), overlay_png(&s)] {
            assert_eq!(&png[1..4], b"PNG");
            assert!(png.len() > 1000);
        }
    }
}
