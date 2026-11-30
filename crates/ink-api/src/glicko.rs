//! Glicko-2 (Glickman, 2013): ratings for the duel ladder. Each duel is
//! treated as its own rating period with a single game.

pub const TAU: f64 = 0.5;
const SCALE: f64 = 173.7178;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rating {
    pub rating: f64,
    pub rd: f64,
    pub vol: f64,
}

impl Default for Rating {
    fn default() -> Self {
        Rating { rating: 1500.0, rd: 350.0, vol: 0.06 }
    }
}

/// Update `p` after games against `opps` with scores (1 win, 0.5 draw, 0 loss).
pub fn update(p: Rating, games: &[(Rating, f64)]) -> Rating {
    let mu = (p.rating - 1500.0) / SCALE;
    let phi = p.rd / SCALE;
    if games.is_empty() {
        let phi_star = (phi * phi + p.vol * p.vol).sqrt();
        return Rating { rd: (phi_star * SCALE).min(350.0), ..p };
    }
    let g = |phi_j: f64| 1.0 / (1.0 + 3.0 * phi_j * phi_j / (std::f64::consts::PI * std::f64::consts::PI)).sqrt();
    let e = |mu_j: f64, phi_j: f64| 1.0 / (1.0 + (-g(phi_j) * (mu - mu_j)).exp());
    let mut v_inv = 0.0;
    let mut delta_sum = 0.0;
    for (o, s) in games {
        let (mu_j, phi_j) = ((o.rating - 1500.0) / SCALE, o.rd / SCALE);
        let ej = e(mu_j, phi_j);
        v_inv += g(phi_j).powi(2) * ej * (1.0 - ej);
        delta_sum += g(phi_j) * (s - ej);
    }
    let v = 1.0 / v_inv;
    let delta = v * delta_sum;

    // New volatility by the Illinois algorithm.
    let a = (p.vol * p.vol).ln();
    let f = |x: f64| {
        let ex = x.exp();
        ex * (delta * delta - phi * phi - v - ex) / (2.0 * (phi * phi + v + ex).powi(2)) - (x - a) / (TAU * TAU)
    };
    let mut big_a = a;
    let mut big_b = if delta * delta > phi * phi + v {
        (delta * delta - phi * phi - v).ln()
    } else {
        let mut k = 1.0;
        while f(a - k * TAU) < 0.0 {
            k += 1.0;
        }
        a - k * TAU
    };
    let (mut fa, mut fb) = (f(big_a), f(big_b));
    while (big_b - big_a).abs() > 1e-6 {
        let c = big_a + (big_a - big_b) * fa / (fb - fa);
        let fc = f(c);
        if fc * fb <= 0.0 {
            big_a = big_b;
            fa = fb;
        } else {
            fa /= 2.0;
        }
        big_b = c;
        fb = fc;
    }
    let vol = (big_a / 2.0).exp();
    let phi_star = (phi * phi + vol * vol).sqrt();
    let phi_new = 1.0 / (1.0 / (phi_star * phi_star) + 1.0 / v).sqrt();
    let mu_new = mu + phi_new * phi_new * delta_sum;
    Rating { rating: mu_new * SCALE + 1500.0, rd: phi_new * SCALE, vol }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worked example from Glickman's paper.
    #[test]
    fn matches_the_paper() {
        let p = Rating { rating: 1500.0, rd: 200.0, vol: 0.06 };
        let games = [
            (Rating { rating: 1400.0, rd: 30.0, vol: 0.06 }, 1.0),
            (Rating { rating: 1550.0, rd: 100.0, vol: 0.06 }, 0.0),
            (Rating { rating: 1700.0, rd: 300.0, vol: 0.06 }, 0.0),
        ];
        let r = update(p, &games);
        assert!((r.rating - 1464.06).abs() < 0.05, "{r:?}");
        assert!((r.rd - 151.52).abs() < 0.05, "{r:?}");
        assert!((r.vol - 0.05999).abs() < 0.0001, "{r:?}");
    }

    #[test]
    fn winning_raises_and_losing_lowers() {
        let p = Rating::default();
        assert!(update(p, &[(Rating::default(), 1.0)]).rating > 1500.0);
        assert!(update(p, &[(Rating::default(), 0.0)]).rating < 1500.0);
        assert!((update(p, &[(Rating::default(), 0.5)]).rating - 1500.0).abs() < 1e-6);
    }
}
