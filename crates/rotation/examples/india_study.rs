//! Run cargo run --release -p rotation --example india_study > monthly.csv
use chrono::NaiveDate;
use rotation::{MONTH, MomentumLowVol, Panel, Ranker, RotationConfig, backtest, universe};
use std::collections::HashMap;

#[derive(Debug)]
struct Scores(&'static str, HashMap<(usize, usize), f64>);
impl Ranker for Scores {
    fn name(&self) -> &str {
        self.0
    }
    fn score(&self, _: &Panel, s: usize, d: usize) -> Option<f64> {
        self.1.get(&(d, s)).copied()
    }
}

fn mean(r: &[f64]) -> f64 {
    r.iter().sum::<f64>() / r.len() as f64
}
fn fit(r: &[f64], m: &[f64]) -> (f64, f64) {
    let (a, b) = (mean(r), mean(m));
    let beta = r.iter().zip(m).map(|(x, y)| (x - a) * (y - b)).sum::<f64>()
        / m.iter().map(|y| (y - b).powi(2)).sum::<f64>();
    (a - beta * b, beta)
}
fn ranks(rows: &[(usize, Vec<f64>)], k: usize) -> HashMap<usize, f64> {
    let mut pairs: Vec<_> = rows
        .iter()
        .filter_map(|(s, x)| Some((*s, *x.get(k)?)))
        .collect();
    pairs.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut out = HashMap::new();
    let mut start = 0;
    for group in pairs.chunk_by(|a, b| a.1 == b.1) {
        let rank = start as f64 + (group.len() - 1) as f64 / 2.;
        for &(s, _) in group {
            out.insert(s, rank);
        }
        start += group.len();
    }
    out
}
type Error = Box<dyn std::error::Error>;
fn main() -> Result<(), Error> {
    let p = Panel::from_csv(&std::fs::read_to_string("data/daily_nse_2008.csv")?)?;
    let from: NaiveDate = "2011-01-01".parse()?;
    let to = *p.dates().last().ok_or("empty")?;
    let current = MomentumLowVol::new(Default::default())?;
    let c = RotationConfig::recommended();
    let base = backtest(&p, Some(&current), &c, from, to, None)?;
    let mut models: Vec<_> = [
        "steady",
        "alpha_low_vol",
        "residual",
        "high_specific_risk",
        "liquid_250",
        "liquid_100_decile",
    ]
    .into_iter()
    .map(|name| Scores(name, HashMap::new()))
    .collect();
    let year = 12 * MONTH;
    for period in &base.periods {
        let d = p.day_on_or_after(period.entry).ok_or("entry")? - 1;
        let stocks = universe(&p, d, &c.universe);
        let mut market = vec![0.; year];
        let mut sample = Vec::new();
        for (i, s) in stocks.into_iter().enumerate() {
            if let Some(r) = p.daily_returns(s, d, year) {
                for (x, y) in market.iter_mut().zip(&r) {
                    *x += y
                }
                sample.push((s, i, r));
            }
        }
        for x in &mut market {
            *x /= sample.len() as f64;
        }
        let mut rows = Vec::new();
        for (s, i, r) in sample {
            let (alpha, beta) = fit(&r, &market);
            let residual: Vec<_> = r.iter().zip(&market).map(|(x, y)| x - beta * y).collect();
            let iv =
                (residual.iter().map(|x| (x - alpha).powi(2)).sum::<f64>() / year as f64).sqrt();
            let m = p.momentum(s, d, year, MONTH).ok_or("momentum")?;
            let consistency = r
                .iter()
                .take(year - MONTH)
                .map(|&x| {
                    if x > 0. {
                        1.
                    } else if x < 0. {
                        -1.
                    } else {
                        0.
                    }
                })
                .sum::<f64>();
            let adj = residual.iter().take(year - MONTH).sum::<f64>() / iv;
            let score = current.score(&p, s, d).ok_or("baseline")?;
            let vol = p.volatility(s, d, year).ok_or("vol")?;
            rows.push((
                s,
                vec![score, consistency, alpha, -vol, m, iv, adj, i as f64],
            ));
        }
        let [baseline, smooth, alpha, low, mom, iv] = [0, 1, 2, 3, 4, 5].map(|k| ranks(&rows, k));
        for (s, x) in rows {
            let get = |v: &HashMap<usize, f64>| v.get(&s).copied().ok_or("rank");
            let [_, _, _, _, m, _, adj, i] = x.as_slice() else {
                return Err("fields".into());
            };
            let values = [
                Some(get(&baseline)? + get(&smooth)?),
                Some(get(&alpha)? + get(&low)?),
                Some(*adj),
                Some(get(&mom)? + get(&iv)?),
                (*i < 250.).then_some(get(&baseline)?),
                (*i < 100.).then_some(*m),
            ];
            for (model, value) in models.iter_mut().zip(values) {
                if let Some(v) = value {
                    if !v.is_finite() {
                        return Err("nonfinite".into());
                    }
                    model.1.insert((d, s), v);
                }
            }
        }
    }
    println!(
        "model,entry,exit,gross,turnover,net,stress,peak,trough,drawdown,overlap,broken,missing"
    );
    for hold in [30, 20, 40] {
        for ranker in
            std::iter::once(&current as &dyn Ranker).chain(models.iter().map(|m| m as &dyn Ranker))
        {
            let decile = ranker.name() == "liquid_100_decile";
            if decile && hold != 30 {
                continue;
            }
            let n = if decile { 10 } else { hold };
            let config = RotationConfig {
                hold: n,
                exit_rank: Some(if decile { 10 } else { 2 * n }),
                ..c.clone()
            };
            let b = backtest(&p, Some(ranker), &config, from, to, None)?;
            let mut prev = HashMap::new();
            let mut equity = 1.;
            let mut peak = 1.;
            let mut peak_day = from;
            let mut worst = (0., from, from);
            for (x, refx) in b.periods.iter().zip(&base.periods) {
                let a = p.day_on_or_after(x.entry).ok_or("date")?;
                let z = p.day_on_or_after(x.exit).ok_or("date")?;
                if x.holdings.len() != n || x.entry != refx.entry {
                    return Err("alignment".into());
                }
                let weight = 1. / n as f64;
                let turnover = 1.
                    - x.holdings
                        .iter()
                        .map(|s| weight.min(*prev.get(s).unwrap_or(&0.)))
                        .sum::<f64>();
                let fee = turnover * 0.004;
                let mut pos: Vec<_> = x
                    .holdings
                    .iter()
                    .filter_map(|&s| Some((s, p.get(s, a)?.open, 1.)))
                    .collect();
                // Unfilled slots stay in cash. The engine averages only filled names.
                let missing = n - pos.len();
                let gross = x.gross * pos.len() as f64 * weight;
                for d in a..=z {
                    let mut total = missing as f64;
                    for (s, buy, mark) in &mut pos {
                        if let Some(bar) = p.get(*s, d).filter(|_| p.joined(*s, a, d)) {
                            *mark = (if d == z { bar.open } else { bar.close }) / *buy
                        }
                        total += *mark;
                    }
                    let value = equity * (total * weight - fee);
                    if value > peak {
                        peak = value;
                        peak_day = p.date(d).ok_or("peak")?
                    }
                    if value / peak - 1. < worst.0 {
                        worst = (value / peak - 1., peak_day, p.date(d).ok_or("trough")?)
                    }
                    if d == z && (total * weight - 1. - gross).abs() > 1e-8 {
                        return Err("reconcile".into());
                    }
                }
                prev = pos
                    .iter()
                    .map(|(s, _, mark)| (*s, mark * weight / (1. + gross)))
                    .collect();
                equity *= 1. + gross - fee;
                let overlap = x
                    .holdings
                    .iter()
                    .filter(|s| refx.holdings.contains(s))
                    .count();
                let broken = x.holdings.iter().filter(|&&s| !p.joined(s, a, z)).count();
                println!(
                    "{}_{},{},{},{},{},{},{},{},{},{},{},{},{}",
                    ranker.name(),
                    n,
                    x.entry,
                    x.exit,
                    gross,
                    turnover,
                    gross - fee,
                    gross - 2. * fee,
                    worst.1,
                    worst.2,
                    worst.0,
                    overlap,
                    broken,
                    missing
                );
            }
        }
    }
    Ok(())
}
