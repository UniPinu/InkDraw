//! ink-geom: stroke processing for Inkwild.
//!
//! Everything here is a pure function of quantized strokes. Coordinates are
//! integer world units on a 4096-wide grid (`i16`), y pointing down. Only
//! IEEE-exact operations (+, -, *, /, sqrt) are used, so results are
//! bit-identical on every platform.

pub const WORLD_W: i32 = 4096;
pub const WORLD_H: i32 = 2304;
/// World units per physics metre.
pub const UNITS_PER_M: f32 = 64.0;
pub const MAX_STROKES: usize = 64;
pub const MAX_POINTS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct P {
    pub x: i16,
    pub y: i16,
}

impl P {
    pub const fn new(x: i16, y: i16) -> Self {
        P { x, y }
    }
    pub fn dist2(self, o: P) -> i64 {
        let dx = self.x as i64 - o.x as i64;
        let dy = self.y as i64 - o.y as i64;
        dx * dx + dy * dy
    }
    pub fn dist(self, o: P) -> f64 {
        (self.dist2(o) as f64).sqrt()
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ink {
    Graphite = 0,
    Red = 1,
    Blue = 2,
    Green = 3,
    White = 4,
}

impl Ink {
    pub const ALL: [Ink; 5] = [Ink::Graphite, Ink::Red, Ink::Blue, Ink::Green, Ink::White];
    pub fn from_u8(v: u8) -> Option<Ink> {
        Ink::ALL.get(v as usize).copied()
    }
    pub fn name(self) -> &'static str {
        match self {
            Ink::Graphite => "graphite",
            Ink::Red => "red",
            Ink::Blue => "blue",
            Ink::Green => "green",
            Ink::White => "white",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stroke {
    pub ink: Ink,
    pub pts: Vec<P>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum GeomError {
    Empty,
    TooManyStrokes,
    TooManyPoints,
    Malformed,
}

/// Quantize raw float points (world units) to the integer grid, dropping
/// consecutive duplicates. This is the moment a stroke becomes canonical.
pub fn quantize(raw: &[(f32, f32)]) -> Vec<P> {
    let mut out: Vec<P> = Vec::with_capacity(raw.len());
    for &(x, y) in raw {
        let qx = clamp_i16(x, WORLD_W);
        let qy = clamp_i16(y, WORLD_H);
        let p = P::new(qx, qy);
        if out.last() != Some(&p) {
            out.push(p);
        }
    }
    out
}

fn clamp_i16(v: f32, max: i32) -> i16 {
    let r = if v.is_finite() { (v + 0.5).floor() } else { 0.0 };
    (r.max(0.0).min(max as f32)) as i16
}

/// Integer square root (floor).
pub fn isqrt(v: u64) -> u64 {
    if v < 2 {
        return v;
    }
    let mut x = (v as f64).sqrt() as u64;
    while x * x > v {
        x -= 1;
    }
    while (x + 1) * (x + 1) <= v {
        x += 1;
    }
    x
}

/// Polyline length in whole world units (sum of floored segment lengths).
pub fn length(pts: &[P]) -> u64 {
    pts.windows(2).map(|w| isqrt(w[0].dist2(w[1]) as u64)).sum()
}

/// Ramer–Douglas–Peucker simplification with tolerance `eps` world units.
pub fn simplify(pts: &[P], eps: f64) -> Vec<P> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let mut best = 0.0f64;
        let mut idx = 0usize;
        for i in a + 1..b {
            let d = seg_dist(pts[i], pts[a], pts[b]);
            if d > best {
                best = d;
                idx = i;
            }
        }
        if best > eps && idx != 0 {
            keep[idx] = true;
            stack.push((a, idx));
            stack.push((idx, b));
        }
    }
    pts.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

/// Distance from point `p` to segment `ab`.
pub fn seg_dist(p: P, a: P, b: P) -> f64 {
    let (px, py) = (p.x as f64, p.y as f64);
    let (ax, ay) = (a.x as f64, a.y as f64);
    let (bx, by) = (b.x as f64, b.y as f64);
    let (dx, dy) = (bx - ax, by - ay);
    let l2 = dx * dx + dy * dy;
    if l2 == 0.0 {
        return ((px - ax) * (px - ax) + (py - ay) * (py - ay)).sqrt();
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / l2).clamp(0.0, 1.0);
    let (cx, cy) = (ax + t * dx, ay + t * dy);
    ((px - cx) * (px - cx) + (py - cy) * (py - cy)).sqrt()
}

/// Distance from a point to a polyline.
pub fn polyline_dist(p: P, line: &[P]) -> f64 {
    match line.len() {
        0 => f64::INFINITY,
        1 => p.dist(line[0]),
        _ => line
            .windows(2)
            .map(|w| seg_dist(p, w[0], w[1]))
            .fold(f64::INFINITY, f64::min),
    }
}

/// Ink cost in integer micro-units. `cost_per_unit[ink]` is micro-ink per
/// world unit of line. Cost never decreases when a stroke grows.
pub fn ink_cost(strokes: &[Stroke], cost_per_unit: &[u64; 5]) -> u64 {
    strokes
        .iter()
        .map(|s| length(&s.pts).max(1) * cost_per_unit[s.ink as usize])
        .sum()
}

/// FNV-1a, 64-bit. Used for canonical hashes and state hashes.
#[derive(Clone, Copy)]
pub struct Fnv(pub u64);
impl Default for Fnv {
    fn default() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
}
impl Fnv {
    pub fn byte(&mut self, b: u8) {
        self.0 ^= b as u64;
        self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
    }
    pub fn bytes(&mut self, bs: &[u8]) {
        for &b in bs {
            self.byte(b);
        }
    }
    pub fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
    pub fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
}

/// Canonical hash: translation-invariant (the drawing is moved so its bounding
/// box starts at the origin), sensitive to ink, stroke order and shape. This is
/// the Reader's cache key.
pub fn canonical_hash(strokes: &[Stroke]) -> u64 {
    let (min, _) = bbox_all(strokes);
    let mut h = Fnv::default();
    h.u32(strokes.len() as u32);
    for s in strokes {
        h.byte(s.ink as u8);
        h.u32(s.pts.len() as u32);
        for p in &s.pts {
            h.bytes(&((p.x - min.x) as u16).to_le_bytes());
            h.bytes(&((p.y - min.y) as u16).to_le_bytes());
        }
    }
    h.0
}

pub fn bbox(pts: &[P]) -> (P, P) {
    let mut min = P::new(i16::MAX, i16::MAX);
    let mut max = P::new(i16::MIN, i16::MIN);
    for p in pts {
        min.x = min.x.min(p.x);
        min.y = min.y.min(p.y);
        max.x = max.x.max(p.x);
        max.y = max.y.max(p.y);
    }
    (min, max)
}

pub fn bbox_all(strokes: &[Stroke]) -> (P, P) {
    let mut min = P::new(i16::MAX, i16::MAX);
    let mut max = P::new(i16::MIN, i16::MIN);
    for s in strokes {
        let (a, b) = bbox(&s.pts);
        min.x = min.x.min(a.x);
        min.y = min.y.min(a.y);
        max.x = max.x.max(b.x);
        max.y = max.y.max(b.y);
    }
    (min, max)
}

/// Per-stroke geometry summary, the input the Reader works from.
#[derive(Clone, Debug)]
pub struct StrokeInfo {
    pub min: P,
    pub max: P,
    pub len: u64,
    pub closed: bool,
    /// Absolute enclosed area (shoelace) in square units, only meaningful when closed.
    pub area: u64,
    pub centroid: P,
    pub first: P,
    pub last: P,
    /// Number of sharp direction reversals (> ~110 degrees), a zigzag measure.
    pub sharp_turns: u32,
    /// Endpoint distance / path length, in percent (100 = perfectly straight).
    pub straightness: u32,
}

impl StrokeInfo {
    pub fn w(&self) -> i32 {
        self.max.x as i32 - self.min.x as i32
    }
    pub fn h(&self) -> i32 {
        self.max.y as i32 - self.min.y as i32
    }
    pub fn diag(&self) -> f64 {
        self.min.dist(self.max)
    }
}

pub fn stroke_info(pts: &[P]) -> StrokeInfo {
    let (min, max) = bbox(pts);
    let len = length(pts);
    let first = pts[0];
    let last = *pts.last().unwrap();
    let diag = min.dist(max);
    let gap = first.dist(last);
    let extent_ok = {
        let w = (max.x - min.x) as f64;
        let h = (max.y - min.y) as f64;
        w.min(h) > 0.18 * w.max(h)
    };
    let closed = pts.len() >= 4 && extent_ok && gap <= (0.28 * diag).max(14.0) && len as f64 > 1.7 * diag.max(1.0);
    let mut area2: i64 = 0;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        area2 += a.x as i64 * b.y as i64 - b.x as i64 * a.y as i64;
    }
    let (mut sx, mut sy) = (0i64, 0i64);
    for p in pts {
        sx += p.x as i64;
        sy += p.y as i64;
    }
    let n = pts.len() as i64;
    let centroid = P::new((sx / n) as i16, (sy / n) as i16);
    // Sharp turns on a lightly simplified copy so jitter doesn't count.
    let simp = simplify(pts, 3.0);
    let mut sharp = 0;
    for w in simp.windows(3) {
        let (ax, ay) = ((w[1].x - w[0].x) as i64, (w[1].y - w[0].y) as i64);
        let (bx, by) = ((w[2].x - w[1].x) as i64, (w[2].y - w[1].y) as i64);
        let dot = ax * bx + ay * by;
        let la = ((ax * ax + ay * ay) as f64).sqrt();
        let lb = ((bx * bx + by * by) as f64).sqrt();
        if la > 6.0 && lb > 6.0 && (dot as f64) < -0.35 * la * lb {
            sharp += 1;
        }
    }
    let straightness = if len == 0 { 100 } else { ((gap * 100.0) / len as f64).min(100.0) as u32 };
    StrokeInfo {
        min,
        max,
        len,
        closed,
        area: (area2.unsigned_abs()) / 2,
        centroid,
        first,
        last,
        sharp_turns: sharp,
        straightness,
    }
}

/// Binary wire format shared with the client:
/// `u16 n_strokes`, then per stroke `u8 ink, u8 0, u16 n_points, n × (i16 x, i16 y)`,
/// all little-endian.
pub fn decode_strokes(buf: &[u8]) -> Result<Vec<Stroke>, GeomError> {
    let rd16 = |o: usize| -> Result<u16, GeomError> {
        buf.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or(GeomError::Malformed)
    };
    let n = rd16(0)? as usize;
    if n == 0 {
        return Err(GeomError::Empty);
    }
    if n > MAX_STROKES {
        return Err(GeomError::TooManyStrokes);
    }
    let mut o = 2;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let ink = Ink::from_u8(*buf.get(o).ok_or(GeomError::Malformed)?).ok_or(GeomError::Malformed)?;
        let np = rd16(o + 2)? as usize;
        o += 4;
        if np > MAX_POINTS {
            return Err(GeomError::TooManyPoints);
        }
        let mut pts = Vec::with_capacity(np);
        for _ in 0..np {
            let x = rd16(o)? as i16;
            let y = rd16(o + 2)? as i16;
            o += 4;
            pts.push(P::new(x.clamp(0, WORLD_W as i16), y.clamp(0, WORLD_H as i16)));
        }
        pts.dedup();
        if !pts.is_empty() {
            out.push(Stroke { ink, pts });
        }
    }
    if out.is_empty() {
        return Err(GeomError::Empty);
    }
    Ok(out)
}

pub fn encode_strokes(strokes: &[Stroke]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&(strokes.len() as u16).to_le_bytes());
    for s in strokes {
        v.push(s.ink as u8);
        v.push(0);
        v.extend_from_slice(&(s.pts.len() as u16).to_le_bytes());
        for p in &s.pts {
            v.extend_from_slice(&p.x.to_le_bytes());
            v.extend_from_slice(&p.y.to_le_bytes());
        }
    }
    v
}

/// Test and tooling helper: build a stroke from a list of integer points.
pub fn stroke(ink: Ink, pts: &[(i16, i16)]) -> Stroke {
    Stroke { ink, pts: pts.iter().map(|&(x, y)| P::new(x, y)).collect() }
}

/// Helper: a closed ellipse as a stroke (used by tests, golden sessions and bots).
pub fn ellipse(ink: Ink, cx: i16, cy: i16, rx: i16, ry: i16, n: usize) -> Stroke {
    // Fixed table-free construction using a rational parametrisation so it is
    // exact everywhere: x = (1-t^2)/(1+t^2), y = 2t/(1+t^2).
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let a = i as f64 / n as f64; // 0..1 around the circle
        // map a to t over four quadrants using tan half-angle on [-1, 1] twice
        let (c, s) = unit_circle(a);
        pts.push(P::new((cx as f64 + c * rx as f64) as i16, (cy as f64 + s * ry as f64) as i16));
    }
    Stroke { ink, pts }
}

/// Point on the unit circle at fraction `a` of a full turn, using only exact ops.
fn unit_circle(a: f64) -> (f64, f64) {
    // Quadrant index, then the tan-half-angle parameter t in [0, 1] covers a
    // quarter turn exactly; spacing is slightly non-uniform, which is fine.
    let q = (a * 4.0).floor().clamp(0.0, 3.0);
    let t = a * 4.0 - q;
    let (c, s) = ((1.0 - t * t) / (1.0 + t * t), (2.0 * t) / (1.0 + t * t));
    match q as i32 {
        0 => (c, s),
        1 => (-s, c),
        2 => (-c, -s),
        _ => (s, -c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn range(&mut self, n: i32) -> i16 {
            (self.next() % n as u64) as i16
        }
    }

    const COST: [u64; 5] = [1000, 2000, 2000, 1500, 2000];

    #[test]
    fn quantize_dedupes_and_clamps() {
        let q = quantize(&[(1.2, 1.2), (1.4, 0.9), (-5.0, 9999.0)]);
        assert_eq!(q, vec![P::new(1, 1), P::new(0, WORLD_H as i16)]);
    }

    #[test]
    fn hash_is_translation_invariant_but_shape_sensitive() {
        let a = vec![stroke(Ink::Graphite, &[(10, 10), (50, 10), (50, 40)])];
        let b = vec![stroke(Ink::Graphite, &[(110, 210), (150, 210), (150, 240)])];
        let c = vec![stroke(Ink::Red, &[(10, 10), (50, 10), (50, 40)])];
        let d = vec![stroke(Ink::Graphite, &[(10, 10), (50, 10), (50, 41)])];
        assert_eq!(canonical_hash(&a), canonical_hash(&b));
        assert_ne!(canonical_hash(&a), canonical_hash(&c));
        assert_ne!(canonical_hash(&a), canonical_hash(&d));
    }

    /// Property: ink cost never decreases when a stroke grows.
    #[test]
    fn ink_cost_is_monotonic_in_stroke_growth() {
        let mut rng = Rng(0x1234_5678_9abc_def1);
        for _ in 0..500 {
            let ink = Ink::from_u8((rng.next() % 5) as u8).unwrap();
            let mut s = Stroke { ink, pts: vec![P::new(rng.range(4096), rng.range(2304))] };
            let mut prev = ink_cost(std::slice::from_ref(&s), &COST);
            for _ in 0..40 {
                s.pts.push(P::new(rng.range(4096), rng.range(2304)));
                let c = ink_cost(std::slice::from_ref(&s), &COST);
                assert!(c >= prev, "cost shrank: {prev} -> {c}");
                prev = c;
            }
        }
    }

    #[test]
    fn wire_format_roundtrips() {
        let s = vec![stroke(Ink::Blue, &[(1, 2), (3, 4)]), stroke(Ink::Green, &[(9, 9)])];
        assert_eq!(decode_strokes(&encode_strokes(&s)).unwrap(), s);
        assert_eq!(decode_strokes(&[0, 0]), Err(GeomError::Empty));
        assert_eq!(decode_strokes(&[1, 0, 9]), Err(GeomError::Malformed));
    }

    #[test]
    fn closed_and_open_detection() {
        let circle = ellipse(Ink::Graphite, 500, 500, 100, 80, 40);
        let info = stroke_info(&circle.pts);
        assert!(info.closed);
        assert!(info.area > 20_000);
        let line = stroke(Ink::Graphite, &[(0, 0), (100, 3), (200, 0)]);
        let li = stroke_info(&line.pts);
        assert!(!li.closed);
        assert!(li.straightness > 95);
        let zig = stroke(Ink::Graphite, &[(0, 0), (20, 30), (40, 0), (60, 30), (80, 0), (100, 30)]);
        assert!(stroke_info(&zig.pts).sharp_turns >= 3);
    }

    #[test]
    fn simplify_keeps_corners() {
        let pts: Vec<P> = (0..=100).map(|i| P::new(i, 0)).chain((1..=100).map(|i| P::new(100, i))).collect();
        let s = simplify(&pts, 2.0);
        assert_eq!(s, vec![P::new(0, 0), P::new(100, 0), P::new(100, 100)]);
    }
}
