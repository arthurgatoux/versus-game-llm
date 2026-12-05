//! Score Bradley-Terry sur des paires de parties, avec IC à 95 % par bootstrap.

use std::collections::BTreeMap;

use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};

pub const ITERATIONS: usize = 500;
/// Moyenne des scores d'un jeu, échelle type Elo.
const MEAN: f64 = 1500.0;

#[derive(Debug, Clone)]
pub struct Match {
    pub white: String,
    pub black: String,
    /// 1 victoire des blancs, 0,5 nulle, 0 victoire des noirs.
    pub white_score: f64,
}

pub type Pair = [Match; 2];
pub type Scores = BTreeMap<String, f64>;

/// Ajustement MM. Chaque modèle reçoit une nulle virtuelle contre un adversaire
/// moyen, pour que les scores restent finis (modèle invaincu, graphe non connexe).
pub fn fit<'a>(matches: impl Iterator<Item = &'a Match>) -> Scores {
    let mut ids: BTreeMap<&str, usize> = BTreeMap::new();
    let mut games = Vec::new();
    for m in matches {
        let next = ids.len();
        let white = *ids.entry(&m.white).or_insert(next);
        let next = ids.len();
        let black = *ids.entry(&m.black).or_insert(next);
        games.push((white, black, m.white_score));
    }
    let n = ids.len();
    let mut wins = vec![0.5; n];
    let mut met: BTreeMap<(usize, usize), f64> = BTreeMap::new();
    for &(white, black, score) in &games {
        wins[white] += score;
        wins[black] += 1.0 - score;
        *met.entry((white.min(black), white.max(black))).or_default() += 1.0;
    }
    let mut strength = vec![1.0_f64; n];
    for _ in 0..1000 {
        let mut denominator: Vec<f64> = strength.iter().map(|p| 1.0 / (p + 1.0)).collect();
        for (&(a, b), &count) in &met {
            let share = count / (strength[a] + strength[b]);
            denominator[a] += share;
            denominator[b] += share;
        }
        let mut moved = 0.0_f64;
        for i in 0..n {
            let next = wins[i] / denominator[i];
            moved = moved.max((next / strength[i]).ln().abs());
            strength[i] = next;
        }
        if moved < 1e-7 {
            break;
        }
    }
    let elo: Vec<f64> = strength.iter().map(|p| 400.0 * p.log10()).collect();
    let shift = MEAN - elo.iter().sum::<f64>() / n.max(1) as f64;
    ids.into_iter()
        .map(|(name, i)| (name.to_owned(), elo[i] + shift))
        .collect()
}

/// Rééchantillonne les paires, jamais les parties isolées.
pub fn bootstrap(pairs: &[Pair], seed: u64) -> Vec<Scores> {
    if pairs.is_empty() {
        return Vec::new();
    }
    let mut rng = StdRng::seed_from_u64(seed);
    (0..ITERATIONS)
        .map(|_| {
            let picked: Vec<&Pair> = (0..pairs.len())
                .map(|_| &pairs[rng.random_range(0..pairs.len())])
                .collect();
            fit(picked.into_iter().flatten())
        })
        .collect()
}

/// Percentiles 2,5 et 97,5.
pub fn interval(mut values: Vec<f64>) -> Option<(f64, f64)> {
    values.sort_by(f64::total_cmp);
    let last = values.len().checked_sub(1)?;
    let at = |q: f64| values[(q * last as f64).round() as usize];
    Some((at(0.025), at(0.975)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(a: &str, b: &str, first: f64, second: f64) -> Pair {
        let game = |white: &str, black: &str, white_score| Match {
            white: white.into(),
            black: black.into(),
            white_score,
        };
        [game(a, b, first), game(b, a, second)]
    }

    #[test]
    fn stronger_model_ranks_higher_and_stays_finite() {
        let pairs = vec![pair("a", "b", 1.0, 0.0); 10];
        let s = fit(pairs.iter().flatten());
        assert!(s["a"] > s["b"] + 300.0 && s["a"].is_finite());
        assert!((s["a"] + s["b"] - 2.0 * MEAN).abs() < 1e-6);
    }

    #[test]
    fn draws_give_equal_scores() {
        let pairs = [pair("a", "b", 0.5, 0.5), pair("a", "b", 1.0, 1.0)];
        let s = fit(pairs.iter().flatten());
        assert!((s["a"] - s["b"]).abs() < 1e-3);
    }

    #[test]
    fn matches_bradley_terry_odds() {
        // 750 points sur 1000 : cotes 3 contre 1, soit environ 191 points Elo.
        let mut pairs = vec![pair("a", "b", 1.0, 0.0); 250];
        pairs.extend(vec![pair("a", "b", 0.5, 0.5); 250]);
        let s = fit(pairs.iter().flatten());
        assert!(
            (s["a"] - s["b"] - 400.0 * 3.0_f64.log10()).abs() < 2.0,
            "{s:?}"
        );
    }

    #[test]
    fn interval_brackets_the_estimate() {
        let mut pairs = vec![pair("a", "b", 1.0, 0.0); 12];
        pairs.extend(vec![pair("a", "b", 0.0, 1.0); 8]);
        let point = fit(pairs.iter().flatten())["a"];
        let samples = bootstrap(&pairs, 1);
        let (low, high) = interval(samples.iter().map(|s| s["a"]).collect()).unwrap();
        assert!(low < point && point < high, "{low} {point} {high}");
        assert_eq!(interval(Vec::new()), None);
    }
}
