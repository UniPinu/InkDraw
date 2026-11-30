//! ink-reader: turns strokes into a recipe.
//!
//! This crate holds the on-device Reader: a fast geometric reading that runs
//! in WASM in well under 50 ms. In the full architecture a Claude vision model
//! confirms or corrects it server-side; the recipe schema here is the same
//! strict schema that model must answer in. A recipe is a pure function of the
//! strokes and `READER_VERSION`, and recipes are never re-read: old creatures
//! keep the reading they were born with.

use ink_geom::{polyline_dist, stroke_info, Fnv, Ink, Stroke, StrokeInfo, P};

pub const READER_VERSION: u16 = 1;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// A puppet: one controlled body, strokes skinned to bones.
    Creature = 0,
    /// A rigid object made of thick strokes (planks, frames, contraptions).
    Rigid = 1,
    /// A rope or bridge: a jointed chain that sags and swings.
    Rope = 2,
    /// A closed shape with nothing attached: a solid lump.
    Boulder = 3,
}

impl Kind {
    pub fn from_u8(v: u8) -> Option<Kind> {
        [Kind::Creature, Kind::Rigid, Kind::Rope, Kind::Boulder].get(v as usize).copied()
    }
    pub fn name(self) -> &'static str {
        match self {
            Kind::Creature => "creature",
            Kind::Rigid => "rigid",
            Kind::Rope => "rope",
            Kind::Boulder => "boulder",
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MarkKind {
    Body = 0,
    Head = 1,
    Eye = 2,
    Leg = 3,
    Wing = 4,
    Tail = 5,
    Spike = 6,
}

impl MarkKind {
    pub fn name(self) -> &'static str {
        match self {
            MarkKind::Body => "body",
            MarkKind::Head => "head",
            MarkKind::Eye => "eye",
            MarkKind::Leg => "leg",
            MarkKind::Wing => "wing",
            MarkKind::Tail => "tail",
            MarkKind::Spike => "spike",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub kind: MarkKind,
    /// Indices into the drawing's strokes.
    pub strokes: Vec<u16>,
    /// Where the Mark attaches to its parent (its bone pivot), world units.
    pub anchor: P,
    /// The far end of the Mark (foot, wing tip), world units.
    pub tip: P,
    /// Parent Mark index; `None` for the body.
    pub parent: Option<u16>,
    /// Total stroke length of this Mark, world units.
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub reader_version: u16,
    pub kind: Kind,
    /// 0..=100
    pub confidence: u8,
    /// +1 faces right, -1 faces left.
    pub facing: i8,
    /// Ink with the most line length.
    pub ink: Ink,
    pub marks: Vec<Mark>,
    pub hash: u64,
}

impl Recipe {
    pub fn count(&self, k: MarkKind) -> usize {
        self.marks.iter().filter(|m| m.kind == k).count()
    }
    pub fn size_of(&self, k: MarkKind) -> u64 {
        self.marks.iter().filter(|m| m.kind == k).map(|m| m.size).sum()
    }
    pub fn body(&self) -> Option<&Mark> {
        self.marks.iter().find(|m| m.kind == MarkKind::Body)
    }

    /// The species signature: kind, ink and the multiset of Marks. Two
    /// drawings with the same signature are the same species in the Lexicon.
    pub fn signature(&self) -> u64 {
        let mut h = Fnv::default();
        h.byte(self.kind as u8);
        h.byte(self.ink as u8);
        for k in [MarkKind::Head, MarkKind::Eye, MarkKind::Leg, MarkKind::Wing, MarkKind::Tail, MarkKind::Spike] {
            h.byte(self.count(k).min(8) as u8);
        }
        h.0
    }

    /// A pronounceable species name derived from the signature.
    pub fn species_name(&self) -> String {
        const A: [&str; 16] = [
            "Quill", "Smudge", "Blot", "Scrib", "Ink", "Graph", "Dash", "Loop", "Nib", "Doodle", "Squig", "Hatch",
            "Swash", "Daub", "Kern", "Serif",
        ];
        const B: [&str; 16] = [
            "a", "o", "i", "e", "u", "ae", "io", "ou", "y", "ee", "oo", "ia", "ea", "oa", "ui", "ei",
        ];
        const C: [&str; 16] = [
            "pod", "wing", "back", "tail", "fang", "rump", "mite", "loper", "glider", "crawler", "snout", "hopper",
            "drake", "beetle", "moth", "newt",
        ];
        let s = self.signature();
        let ink = match self.ink {
            Ink::Graphite => "",
            Ink::Red => "Ember ",
            Ink::Blue => "Tide ",
            Ink::Green => "Moss ",
            Ink::White => "Cloud ",
        };
        let tail = match self.kind {
            Kind::Creature => C[((s >> 8) & 15) as usize],
            Kind::Rigid => "plank",
            Kind::Rope => "vine",
            Kind::Boulder => "stone",
        };
        format!("{ink}{}{}{}", A[(s & 15) as usize], B[((s >> 4) & 15) as usize], tail)
    }

    pub fn to_json(&self) -> String {
        let mut j = String::with_capacity(256);
        j.push_str(&format!(
            "{{\"readerVersion\":{},\"kind\":\"{}\",\"confidence\":{},\"facing\":{},\"ink\":\"{}\",\"hash\":\"{:016x}\",\"signature\":\"{:016x}\",\"species\":\"{}\",\"marks\":[",
            self.reader_version,
            self.kind.name(),
            self.confidence,
            self.facing,
            self.ink.name(),
            self.hash,
            self.signature(),
            self.species_name()
        ));
        for (i, m) in self.marks.iter().enumerate() {
            if i > 0 {
                j.push(',');
            }
            let strokes: Vec<String> = m.strokes.iter().map(|s| s.to_string()).collect();
            j.push_str(&format!(
                "{{\"kind\":\"{}\",\"strokes\":[{}],\"anchor\":[{},{}],\"tip\":[{},{}],\"parent\":{},\"size\":{}}}",
                m.kind.name(),
                strokes.join(","),
                m.anchor.x,
                m.anchor.y,
                m.tip.x,
                m.tip.y,
                m.parent.map(|p| p.to_string()).unwrap_or_else(|| "null".into()),
                m.size
            ));
        }
        j.push_str("]}");
        j
    }
}

/// Read a drawing. Never fails for a non-empty drawing: anything that isn't a
/// creature is read as an object.
pub fn read(strokes: &[Stroke]) -> Recipe {
    let infos: Vec<StrokeInfo> = strokes.iter().map(|s| stroke_info(&s.pts)).collect();
    let hash = ink_geom::canonical_hash(strokes);
    let ink = dominant_ink(strokes, &infos);

    // The body is the largest closed stroke.
    let body = infos
        .iter()
        .enumerate()
        .filter(|(_, i)| i.closed && i.diag() > 40.0)
        .max_by_key(|(idx, i)| (i.area, std::cmp::Reverse(*idx)))
        .map(|(idx, _)| idx);

    let Some(bi) = body else {
        return read_object(strokes, &infos, ink, hash);
    };

    let b = &infos[bi];
    let r = (b.w().max(b.h()) as f64) / 2.0; // body radius
    let c = b.centroid;
    let attach = (0.22 * r).max(18.0);
    let mut marks: Vec<Mark> = vec![Mark {
        kind: MarkKind::Body,
        strokes: vec![bi as u16],
        anchor: c,
        tip: c,
        parent: None,
        size: b.len,
    }];
    let mut assigned = vec![false; strokes.len()];
    assigned[bi] = true;

    let inside = |p: P, i: &StrokeInfo, pad: i16| -> bool {
        p.x >= i.min.x - pad && p.x <= i.max.x + pad && p.y >= i.min.y - pad && p.y <= i.max.y + pad
    };

    // Pass 1: closed shapes (eyes, head, closed wings).
    let mut head: Option<usize> = None;
    let mut order: Vec<usize> = (0..strokes.len()).filter(|&i| i != bi).collect();
    // Bigger closed things first so the head is claimed before eyes inside it.
    order.sort_by_key(|&i| (std::cmp::Reverse(infos[i].area), i));
    for &i in &order {
        let s = &infos[i];
        if !s.closed && s.len as f64 > 0.25 * r {
            continue;
        }
        let small = s.diag() < 0.55 * r;
        let in_body = inside(s.centroid, b, 0);
        let touch_body = polyline_dist(s.centroid, &strokes[bi].pts) < s.diag() / 2.0 + attach
            || strokes[i].pts.iter().any(|p| polyline_dist(*p, &strokes[bi].pts) < attach);
        let in_head = head.is_some_and(|h| inside(s.centroid, &infos[h], 0));
        if small && (in_body || in_head) {
            let parent = if in_head { marks.iter().position(|m| m.kind == MarkKind::Head) } else { Some(0) };
            marks.push(Mark {
                kind: MarkKind::Eye,
                strokes: vec![i as u16],
                anchor: s.centroid,
                tip: s.centroid,
                parent: parent.map(|p| p as u16),
                size: s.len,
            });
            assigned[i] = true;
        } else if s.closed && touch_body && !in_body {
            let above = (s.centroid.y as f64) < c.y as f64 - 0.45 * r;
            if above && s.diag() > 0.5 * r {
                let anchor = nearest_on(&strokes[i].pts, &strokes[bi].pts);
                marks.push(Mark { kind: MarkKind::Wing, strokes: vec![i as u16], anchor, tip: farthest_from(&strokes[i].pts, anchor), parent: Some(0), size: s.len });
                assigned[i] = true;
            } else if head.is_none() && s.diag() > 0.3 * r {
                let anchor = nearest_on(&strokes[i].pts, &strokes[bi].pts);
                head = Some(i);
                marks.push(Mark { kind: MarkKind::Head, strokes: vec![i as u16], anchor, tip: s.centroid, parent: Some(0), size: s.len });
                assigned[i] = true;
            }
        }
    }
    // Eyes drawn before the head was found: re-check unassigned small closed strokes inside the head.
    if let Some(h) = head {
        let hm = marks.iter().position(|m| m.kind == MarkKind::Head).unwrap() as u16;
        for i in 0..strokes.len() {
            if !assigned[i] && infos[i].diag() < 0.55 * r && inside(infos[i].centroid, &infos[h], 0) {
                marks.push(Mark { kind: MarkKind::Eye, strokes: vec![i as u16], anchor: infos[i].centroid, tip: infos[i].centroid, parent: Some(hm), size: infos[i].len });
                assigned[i] = true;
            }
        }
    }

    // Pass 2: open strokes attached to the body or head.
    let attach_targets: Vec<(usize, u16)> = {
        let mut v = vec![(bi, 0u16)];
        if let Some(h) = head {
            v.push((h, marks.iter().position(|m| m.kind == MarkKind::Head).unwrap() as u16));
        }
        v
    };
    for i in 0..strokes.len() {
        if assigned[i] {
            continue;
        }
        let s = &infos[i];
        let pts = &strokes[i].pts;
        let mut best: Option<(f64, P, P, u16, usize)> = None; // dist, attach pt, free end, parent mark, target stroke
        for &(t, pm) in &attach_targets {
            for (a, f) in [(s.first, s.last), (s.last, s.first)] {
                let d = polyline_dist(a, &strokes[t].pts);
                let ok = d < attach || inside(a, &infos[t], 0) && !inside(f, &infos[t], 0);
                if ok && best.as_ref().is_none_or(|bb| d < bb.0) {
                    best = Some((d, a, f, pm, t));
                }
            }
        }
        let Some((_, a, f, pm, _)) = best else { continue };
        let (vx, vy) = ((f.x - a.x) as f64, (f.y - a.y) as f64);
        let vl = (vx * vx + vy * vy).sqrt().max(1.0);
        let hw = (b.w() as f64 / 2.0).max(1.0);
        let off = (a.x - c.x) as f64;
        let on_side = off.abs() >= 0.55 * hw && vx * off > 0.0 && vx.abs() >= 0.45 * vl;
        let kind = if s.sharp_turns >= 3 {
            MarkKind::Spike
        } else if vy > 0.55 * vl {
            MarkKind::Leg
        } else if on_side {
            if s.len as f64 > 0.35 * r { MarkKind::Tail } else { MarkKind::Spike }
        } else if vy < -0.35 * vl {
            if s.len as f64 > 0.7 * r { MarkKind::Wing } else { MarkKind::Spike }
        } else if s.len as f64 > 0.35 * r {
            MarkKind::Tail
        } else {
            MarkKind::Spike
        };
        let _ = pts;
        marks.push(Mark { kind, strokes: vec![i as u16], anchor: a, tip: f, parent: Some(pm), size: s.len });
        assigned[i] = true;
    }

    // Pass 3: strokes touching an existing Mark join it (feet, feathers, claws).
    loop {
        let mut changed = false;
        for i in 0..strokes.len() {
            if assigned[i] {
                continue;
            }
            for mi in 1..marks.len() {
                let near = marks[mi].strokes.iter().any(|&ms| {
                    let line = &strokes[ms as usize].pts;
                    polyline_dist(infos[i].first, line) < attach || polyline_dist(infos[i].last, line) < attach
                });
                if near {
                    marks[mi].strokes.push(i as u16);
                    marks[mi].size += infos[i].len;
                    let far = farthest_from(&strokes[i].pts, marks[mi].anchor);
                    if far.dist(marks[mi].anchor) > marks[mi].tip.dist(marks[mi].anchor) {
                        marks[mi].tip = far;
                    }
                    assigned[i] = true;
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            break;
        }
    }

    // Anything left is decoration that rides on the body.
    let mut strays = 0;
    for i in 0..strokes.len() {
        if !assigned[i] {
            marks[0].strokes.push(i as u16);
            strays += 1;
        }
    }

    let n_parts = marks.len() - 1;
    let has_life = marks.iter().any(|m| matches!(m.kind, MarkKind::Leg | MarkKind::Wing | MarkKind::Eye | MarkKind::Head | MarkKind::Tail));
    if !has_life {
        return Recipe { reader_version: READER_VERSION, kind: Kind::Boulder, confidence: if n_parts == 0 { 90 } else { 60 }, facing: 1, ink, marks, hash };
    }

    // Facing: toward the head, else the eyes, else away from the tail.
    let side = |p: P| -> i8 { if p.x as i32 >= c.x as i32 { 1 } else { -1 } };
    let facing = if let Some(h) = marks.iter().find(|m| m.kind == MarkKind::Head) {
        side(h.tip)
    } else if let Some(e) = avg_of(&marks, MarkKind::Eye) {
        if (e.x as i32 - c.x as i32).abs() as f64 > 0.12 * r { side(e) } else { 1 }
    } else if let Some(t) = marks.iter().find(|m| m.kind == MarkKind::Tail) {
        -side(t.tip)
    } else {
        1
    };

    let kinds = [MarkKind::Head, MarkKind::Eye, MarkKind::Leg, MarkKind::Wing, MarkKind::Tail, MarkKind::Spike];
    let distinct = kinds.iter().filter(|k| marks.iter().any(|m| m.kind == **k)).count() as i32;
    let confidence = (55 + distinct * 9 - strays * 12).clamp(20, 97) as u8;

    // Order Marks so parents always precede children (body first).
    Recipe { reader_version: READER_VERSION, kind: Kind::Creature, confidence, facing, ink, marks, hash }
}

fn read_object(strokes: &[Stroke], infos: &[StrokeInfo], ink: Ink, hash: u64) -> Recipe {
    let (kind, confidence) = if strokes.len() == 1 {
        let s = &infos[0];
        if s.straightness >= 94 {
            (Kind::Rigid, 92)
        } else if s.sharp_turns <= 1 {
            (Kind::Rope, 80)
        } else {
            (Kind::Rigid, 65)
        }
    } else {
        (Kind::Rigid, 70)
    };
    Recipe { reader_version: READER_VERSION, kind, confidence, facing: 1, ink, marks: vec![], hash }
}

fn dominant_ink(strokes: &[Stroke], infos: &[StrokeInfo]) -> Ink {
    let mut by = [0u64; 5];
    for (s, i) in strokes.iter().zip(infos) {
        by[s.ink as usize] += i.len.max(1);
    }
    let mut best = 0;
    for k in 1..5 {
        if by[k] > by[best] {
            best = k;
        }
    }
    Ink::from_u8(best as u8).unwrap()
}

fn nearest_on(pts: &[P], line: &[P]) -> P {
    let mut best = pts[0];
    let mut bd = f64::INFINITY;
    for &p in pts {
        let d = polyline_dist(p, line);
        if d < bd {
            bd = d;
            best = p;
        }
    }
    best
}

fn farthest_from(pts: &[P], a: P) -> P {
    *pts.iter().max_by_key(|p| p.dist2(a)).unwrap()
}

fn avg_of(marks: &[Mark], k: MarkKind) -> Option<P> {
    let v: Vec<P> = marks.iter().filter(|m| m.kind == k).map(|m| m.anchor).collect();
    if v.is_empty() {
        return None;
    }
    let n = v.len() as i32;
    Some(P::new((v.iter().map(|p| p.x as i32).sum::<i32>() / n) as i16, (v.iter().map(|p| p.y as i32).sum::<i32>() / n) as i16))
}

/// Ready-made drawings used by tests, the golden replay and bots.
pub mod samples {
    use ink_geom::{ellipse, stroke, Ink, Stroke};

    /// A four-legged walker with an eye and a tail, centred at (cx, cy).
    pub fn quadruped(ink: Ink, cx: i16, cy: i16) -> Vec<Stroke> {
        vec![
            ellipse(ink, cx, cy, 90, 50, 36),
            ellipse(ink, cx + 50, cy - 18, 8, 8, 10),
            stroke(ink, &[(cx - 60, cy + 38), (cx - 66, cy + 80), (cx - 70, cy + 110)]),
            stroke(ink, &[(cx - 25, cy + 48), (cx - 25, cy + 85), (cx - 27, cy + 110)]),
            stroke(ink, &[(cx + 25, cy + 48), (cx + 26, cy + 85), (cx + 28, cy + 110)]),
            stroke(ink, &[(cx + 60, cy + 38), (cx + 64, cy + 80), (cx + 68, cy + 110)]),
            stroke(ink, &[(cx - 88, cy - 5), (cx - 130, cy - 20), (cx - 160, cy - 45)]),
        ]
    }

    /// A bird: round body, two big wings, an eye, a zigzag beak.
    pub fn bird(ink: Ink, cx: i16, cy: i16) -> Vec<Stroke> {
        vec![
            ellipse(ink, cx, cy, 55, 40, 32),
            stroke(ink, &[(cx - 20, cy - 38), (cx - 60, cy - 110), (cx - 110, cy - 130)]),
            stroke(ink, &[(cx + 15, cy - 39), (cx + 50, cy - 110), (cx + 100, cy - 135)]),
            ellipse(ink, cx + 28, cy - 12, 7, 7, 10),
            stroke(ink, &[(cx + 54, cy - 2), (cx + 72, cy + 4), (cx + 58, cy + 8), (cx + 76, cy + 14), (cx + 54, cy + 18)]),
        ]
    }

    pub fn plank(ink: Ink, x0: i16, y: i16, len: i16) -> Vec<Stroke> {
        vec![stroke(ink, &[(x0, y), (x0 + len / 2, y + 2), (x0 + len, y)])]
    }

    pub fn rope(ink: Ink, x0: i16, y: i16, len: i16) -> Vec<Stroke> {
        let mut pts = Vec::new();
        let n = 12;
        for i in 0..=n {
            let x = x0 + (len as i32 * i / n) as i16;
            let sag = (i * (n - i)) as i16 * 6;
            pts.push((x, y + sag));
        }
        vec![stroke(ink, &pts)]
    }

    pub fn boulder(ink: Ink, cx: i16, cy: i16, r: i16) -> Vec<Stroke> {
        vec![ellipse(ink, cx, cy, r, r * 4 / 5, 28)]
    }
}

#[cfg(test)]
mod tests {
    use super::samples::*;
    use super::*;

    #[test]
    fn reads_a_quadruped() {
        let r = read(&quadruped(Ink::Graphite, 1000, 1000));
        assert_eq!(r.kind, Kind::Creature);
        assert_eq!(r.count(MarkKind::Leg), 4, "{:#?}", r.marks);
        assert_eq!(r.count(MarkKind::Eye), 1);
        assert_eq!(r.count(MarkKind::Tail), 1);
        assert_eq!(r.facing, 1);
        assert!(r.confidence >= 70);
    }

    #[test]
    fn reads_a_bird() {
        let r = read(&bird(Ink::Blue, 1000, 1000));
        assert_eq!(r.kind, Kind::Creature);
        assert_eq!(r.count(MarkKind::Wing), 2, "{:#?}", r.marks);
        assert_eq!(r.count(MarkKind::Spike), 1);
        assert_eq!(r.count(MarkKind::Eye), 1);
        assert_eq!(r.ink, Ink::Blue);
    }

    #[test]
    fn reads_objects() {
        assert_eq!(read(&plank(Ink::Graphite, 100, 100, 600)).kind, Kind::Rigid);
        assert_eq!(read(&rope(Ink::Green, 100, 100, 600)).kind, Kind::Rope);
        assert_eq!(read(&boulder(Ink::Graphite, 500, 500, 80)).kind, Kind::Boulder);
    }

    #[test]
    fn reading_is_translation_invariant_in_kind_and_species() {
        let a = read(&quadruped(Ink::Red, 600, 600));
        let b = read(&quadruped(Ink::Red, 2600, 1400));
        assert_eq!(a.hash, b.hash);
        assert_eq!(a.signature(), b.signature());
        assert_eq!(a.species_name(), b.species_name());
        assert!(a.species_name().starts_with("Ember "));
    }

    #[test]
    fn json_is_well_formed_enough() {
        let j = read(&quadruped(Ink::Graphite, 600, 600)).to_json();
        assert!(j.starts_with('{') && j.ends_with('}'));
        assert!(j.contains("\"kind\":\"leg\""));
    }
}
