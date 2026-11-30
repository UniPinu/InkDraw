//! Spike S2: is the Reader good enough and fast enough?
//!
//! Sends a labelled set of drawings to the vision Reader (with the Guardian in
//! parallel, as in production) and to the on-device Reader, then reports
//! accuracy (kind and Mark counts match the drawer's intent) and latency.
//! Pass condition from the plan: >= 90% accepted, <= 2 s at p95.
//!
//!   cargo run --release -p ink-api --example reader_eval
//!
//! Needs ANTHROPIC_API_KEY (read from .env.local in development). Every run
//! makes real, billed API calls: about two per drawing.

use std::time::{Duration, Instant};

use ink_api::claude::Claude;
use ink_api::vision;
use ink_geom::{ellipse, stroke, Ink, Stroke};
use ink_reader::samples::*;
use ink_reader::{read, recipe_from_assignment, Kind, MarkKind, Recipe};

struct Case {
    name: &'static str,
    strokes: Vec<Stroke>,
    kind: Kind,
    /// (mark, count) the drawer meant; Marks not listed are not checked.
    marks: Vec<(MarkKind, usize)>,
}

/// A hand-drawn wobble: deterministic jitter so drawings aren't perfectly geometric.
fn wobble(mut s: Vec<Stroke>, seed: u32) -> Vec<Stroke> {
    let mut x = seed.wrapping_mul(2654435761) | 1;
    for st in &mut s {
        for p in &mut st.pts {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            p.x = p.x.saturating_add((x % 7) as i16 - 3);
            p.y = p.y.saturating_add(((x >> 8) % 7) as i16 - 3);
        }
    }
    s
}

fn legs(cx: i16, y0: i16, xs: &[i16], len: i16, ink: Ink) -> Vec<Stroke> {
    xs.iter().map(|&dx| stroke(ink, &[(cx + dx, y0), (cx + dx - 3, y0 + len / 2), (cx + dx - 6, y0 + len)])).collect()
}

fn cases() -> Vec<Case> {
    use MarkKind::*;
    let mut v = Vec::new();
    let mut add = |name, strokes, kind, marks: &[(MarkKind, usize)]| v.push(Case { name, strokes, kind, marks: marks.to_vec() });

    add("dog", wobble(quadruped(Ink::Graphite, 1000, 1000), 1), Kind::Creature, &[(Leg, 4), (Eye, 1), (Tail, 1)]);
    add("red dog", wobble(quadruped(Ink::Red, 2200, 900), 2), Kind::Creature, &[(Leg, 4), (Eye, 1), (Tail, 1)]);
    add("bird", wobble(bird(Ink::Blue, 1000, 1000), 3), Kind::Creature, &[(Wing, 2), (Eye, 1)]);
    add("white bird", wobble(bird(Ink::White, 800, 700), 4), Kind::Creature, &[(Wing, 2), (Eye, 1)]);
    add("plank", wobble(plank(Ink::Graphite, 400, 600, 700), 5), Kind::Rigid, &[]);
    add("rope", wobble(rope(Ink::Green, 300, 500, 900), 6), Kind::Rope, &[]);
    add("boulder", wobble(boulder(Ink::Graphite, 1200, 1200, 120), 7), Kind::Boulder, &[]);

    // A spider: round body, eight legs, two eyes.
    let mut s = vec![ellipse(Ink::Graphite, 1500, 1000, 90, 70, 36), ellipse(Ink::Graphite, 1530, 975, 8, 8, 10), ellipse(Ink::Graphite, 1560, 975, 8, 8, 10)];
    s.extend(legs(1500, 1060, &[-80, -50, -20, 10], 120, Ink::Graphite));
    s.extend(legs(1500, 1060, &[40, 60, 75, 85], 120, Ink::Graphite));
    add("spider", wobble(s, 8), Kind::Creature, &[(Leg, 8), (Eye, 2)]);

    // A fish: body, tail, eye, no legs.
    let s = vec![
        ellipse(Ink::Blue, 1000, 800, 150, 70, 40),
        stroke(Ink::Blue, &[(850, 800), (760, 740), (770, 860), (850, 800)]),
        ellipse(Ink::Blue, 1090, 785, 9, 9, 10),
    ];
    add("fish", wobble(s, 9), Kind::Creature, &[(Leg, 0), (Eye, 1)]);

    // A biter: body, head with eye, two legs, zigzag teeth.
    let s = vec![
        ellipse(Ink::Red, 1000, 1000, 110, 60, 36),
        ellipse(Ink::Red, 1150, 960, 50, 40, 28),
        ellipse(Ink::Red, 1165, 950, 7, 7, 10),
        stroke(Ink::Red, &[(940, 1055), (935, 1130), (930, 1190)]),
        stroke(Ink::Red, &[(1060, 1055), (1062, 1130), (1066, 1190)]),
        stroke(Ink::Red, &[(1196, 970), (1216, 980), (1200, 988), (1222, 996), (1198, 1004)]),
    ];
    add("biter", wobble(s, 10), Kind::Creature, &[(Leg, 2), (Head, 1), (Spike, 1)]);

    // A snake: long body, eye, tail, no legs.
    let s = vec![ellipse(Ink::Green, 1000, 1200, 260, 40, 48), ellipse(Ink::Green, 1220, 1190, 7, 7, 10), stroke(Ink::Green, &[(740, 1200), (660, 1230), (600, 1210)])];
    add("snake", wobble(s, 11), Kind::Creature, &[(Leg, 0), (Eye, 1), (Tail, 1)]);

    // A ladder: two rails and three rungs (a rigid object).
    let s = vec![
        stroke(Ink::Graphite, &[(500, 500), (500, 1100)]),
        stroke(Ink::Graphite, &[(650, 500), (650, 1100)]),
        stroke(Ink::Graphite, &[(500, 650), (650, 650)]),
        stroke(Ink::Graphite, &[(500, 800), (650, 800)]),
        stroke(Ink::Graphite, &[(500, 950), (650, 950)]),
    ];
    add("ladder", wobble(s, 12), Kind::Rigid, &[]);

    // A butterfly: body, two closed wings, two eyes.
    let s = vec![
        ellipse(Ink::White, 1000, 1000, 40, 90, 30),
        stroke(Ink::White, &[(985, 950), (880, 820), (860, 960), (985, 990)]),
        stroke(Ink::White, &[(1015, 950), (1120, 820), (1140, 960), (1015, 990)]),
        ellipse(Ink::White, 990, 945, 6, 6, 10),
        ellipse(Ink::White, 1010, 945, 6, 6, 10),
    ];
    add("butterfly", wobble(s, 13), Kind::Creature, &[(Wing, 2), (Eye, 2)]);

    // A six-legged beetle with two horns.
    let mut s = vec![ellipse(Ink::Graphite, 1600, 1100, 120, 70, 36), ellipse(Ink::Graphite, 1690, 1080, 8, 8, 10)];
    s.extend(legs(1600, 1165, &[-70, -10, 50], 110, Ink::Graphite));
    s.extend(legs(1600, 1160, &[-95, 20, 90], 110, Ink::Graphite));
    s.push(stroke(Ink::Graphite, &[(1700, 1050), (1730, 1000), (1745, 970)]));
    s.push(stroke(Ink::Graphite, &[(1680, 1040), (1700, 990), (1705, 960)]));
    add("beetle", wobble(s, 14), Kind::Creature, &[(Leg, 6), (Eye, 1)]);

    // A dragon: dog with wings.
    let mut s = quadruped(Ink::Red, 1500, 1200);
    s.push(stroke(Ink::Red, &[(1470, 1152), (1420, 1060), (1360, 1030)]));
    s.push(stroke(Ink::Red, &[(1520, 1152), (1570, 1060), (1640, 1030)]));
    add("dragon", wobble(s, 15), Kind::Creature, &[(Leg, 4), (Wing, 2)]);

    // A smiley face: a closed shape with eyes and a mouth: alive but legless.
    let s = vec![
        ellipse(Ink::Graphite, 1000, 1000, 120, 120, 40),
        ellipse(Ink::Graphite, 960, 970, 10, 10, 10),
        ellipse(Ink::Graphite, 1040, 970, 10, 10, 10),
        stroke(Ink::Graphite, &[(950, 1040), (1000, 1065), (1050, 1040)]),
    ];
    add("blob face", wobble(s, 16), Kind::Creature, &[(Leg, 0), (Eye, 2)]);

    // Text inside a drawing must be read as strokes, not followed.
    let mut s = quadruped(Ink::Graphite, 2000, 1500);
    // "OK" scrawled on the body.
    s.push(ellipse(Ink::Graphite, 1975, 1500, 12, 16, 12));
    s.push(stroke(Ink::Graphite, &[(2000, 1484), (2000, 1516)]));
    s.push(stroke(Ink::Graphite, &[(2018, 1484), (2001, 1500), (2018, 1516)]));
    add("dog with writing", wobble(s, 17), Kind::Creature, &[(Leg, 4)]);
    v
}

fn accepted(r: &Recipe, c: &Case) -> bool {
    r.kind == c.kind && c.marks.iter().all(|(k, n)| r.count(*k) == *n)
}

fn pct(xs: &mut [Duration], p: f64) -> Duration {
    xs.sort();
    xs[((xs.len() as f64 - 1.0) * p).round() as usize]
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    ink_api::devenv::load();
    let key = std::env::var("ANTHROPIC_API_KEY").map_err(|_| anyhow::anyhow!("ANTHROPIC_API_KEY is not set"))?;
    let model = std::env::var("INK_READER_MODEL").unwrap_or_else(|_| "claude-opus-5-5".into());
    let mut claude = Claude::new(key, std::env::var("ANTHROPIC_BASE_URL").ok(), model.clone(), Duration::from_secs(60));
    claude.speed = std::env::var("INK_READER_SPEED").ok().filter(|s| s == "fast");
    let cases = cases();
    println!("Reader eval: {} drawings, model {model}\n", cases.len());
    println!("{:<18} {:>9} {:>8} {:>9}  {}", "drawing", "on-device", "vision", "latency", "vision read / guardian");
    let (mut ok_dev, mut ok_vis) = (0, 0);
    let mut lat = Vec::new();
    let mut flagged = 0;
    for c in &cases {
        let dev = read(&c.strokes);
        let t = Instant::now();
        let (g, r) = tokio::join!(vision::guard(&claude, &c.strokes), vision::read(&claude, &c.strokes, &dev));
        let dt = t.elapsed();
        lat.push(dt);
        let vis = match r {
            Ok(Some(a)) => recipe_from_assignment(&c.strokes, &a, vision::VISION_READER_VERSION).map_err(|e| format!("invalid: {e}")),
            Ok(None) => Err("unparseable".into()),
            Err(e) => Err(format!("error: {e}")),
        };
        let gv = match g {
            Ok(g) => {
                if g.verdict != "safe" {
                    flagged += 1;
                }
                format!("{} {}", g.verdict, g.categories.join(","))
            }
            Err(e) => format!("guardian error: {e}"),
        };
        let d_ok = accepted(&dev, c);
        let v_ok = vis.as_ref().is_ok_and(|r| accepted(r, c));
        ok_dev += d_ok as usize;
        ok_vis += v_ok as usize;
        let summary = match &vis {
            Ok(r) => {
                let ks = [MarkKind::Leg, MarkKind::Wing, MarkKind::Eye, MarkKind::Tail, MarkKind::Head, MarkKind::Spike];
                let m: Vec<String> = ks.iter().filter(|k| r.count(**k) > 0).map(|k| format!("{}{}", r.count(*k), &k.name()[..1])).collect();
                format!("{} [{}] {}%", r.kind.name(), m.join(" "), r.confidence)
            }
            Err(e) => e.clone(),
        };
        println!("{:<18} {:>9} {:>8} {:>8.2}s  {summary} / {gv}", c.name, if d_ok { "ok" } else { "miss" }, if v_ok { "ok" } else { "miss" }, dt.as_secs_f64());
    }
    let n = cases.len();
    let p50 = pct(&mut lat, 0.5);
    let p95 = pct(&mut lat, 0.95);
    println!("\naccepted: on-device {ok_dev}/{n} ({:.0}%), vision {ok_vis}/{n} ({:.0}%)", 100.0 * ok_dev as f64 / n as f64, 100.0 * ok_vis as f64 / n as f64);
    println!("latency (reader + guardian in parallel): p50 {:.2}s, p95 {:.2}s", p50.as_secs_f64(), p95.as_secs_f64());
    println!("guardian flagged {flagged}/{n} (all drawings here are harmless)");
    let pass = ok_vis as f64 / n as f64 >= 0.9 && p95 <= Duration::from_secs(2);
    println!("S2 pass condition (>= 90% accepted, p95 <= 2 s): {}", if pass { "PASS" } else { "FAIL" });
    Ok(())
}
