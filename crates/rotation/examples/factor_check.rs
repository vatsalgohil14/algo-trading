//! Research only. Run from the repo root with cargo run --release -p rotation --example factor_check
use chrono::NaiveDate;
use rotation::{
    Backtest, MONTH, Momentum, MomentumLowVol, Panel, Ranker, RotationConfig, backtest,
};

#[derive(Debug)]
enum Factor {
    LowRisk,
    NearHigh,
    Scaled,
    Downside,
}
impl Ranker for Factor {
    fn name(&self) -> &str {
        match self {
            Self::LowRisk => "Low volatility",
            Self::NearHigh => "Near high",
            Self::Scaled => "Scaled momentum",
            Self::Downside => "Downside momentum",
        }
    }
    fn score(&self, p: &Panel, s: usize, d: usize) -> Option<f64> {
        let year = 12 * MONTH;
        let v = p.volatility(s, d, year)?;
        if v <= 0.0 {
            return None;
        }
        match self {
            Self::LowRisk => Some(-v),
            Self::NearHigh => {
                let high = (d.checked_sub(year - 1)?..=d)
                    .filter_map(|i| p.get(s, i).map(|b| b.high))
                    .reduce(f64::max)?;
                Some(p.get(s, d)?.close / high)
            }
            Self::Scaled | Self::Downside => {
                let m =
                    (p.momentum(s, d, year, MONTH)? + p.momentum(s, d, 6 * MONTH, MONTH)?) / 2.0;
                let risk = if matches!(self, Self::Downside) {
                    (p.daily_returns(s, d, year)?
                        .iter()
                        .map(|r| r.min(0.0).powi(2))
                        .sum::<f64>()
                        / year as f64
                        * rotation::TRADING_DAYS)
                        .sqrt()
                } else {
                    v
                };
                (risk > 0.0).then(|| m / risk)
            }
        }
    }
}

// Mark positions at each close and rebalance open. Carry the last close on gaps
// and freeze broken series, matching hold_return. Charge replacement costs at entry.
fn daily_dd(p: &Panel, b: &Backtest, weights: &[f64]) -> Option<(f64, NaiveDate, NaiveDate)> {
    let mut peak_day = b.periods.first()?.entry;
    let mut worst = (0.0, peak_day, peak_day);
    let (mut wealth, mut peak) = (1.0, 1.0);
    for (x, w) in b.periods.iter().zip(weights) {
        let a = p.day_on_or_after(x.entry)?;
        let z = p.day_on_or_after(x.exit)?;
        let mut pos: Vec<_> = x
            .holdings
            .iter()
            .filter_map(|&s| Some((s, p.get(s, a)?.open, 1.0)))
            .collect();
        if pos.is_empty() {
            if x.gross != 0.0 || x.turnover != 0.0 {
                return None;
            }
            continue;
        }
        let fee = x.turnover * b.cost_bps / 10000.0;
        for d in a..=z {
            let mut total = 0.0;
            for (s, buy, mark) in &mut pos {
                if let Some(bar) = p.get(*s, d).filter(|_| p.joined(*s, a, d)) {
                    *mark = if d == z { bar.open } else { bar.close } / *buy;
                }
                total += *mark;
            }
            let value = wealth * (1.0 + w * (total / pos.len() as f64 - 1.0) - fee);
            if value > peak {
                peak = value;
                peak_day = p.date(d)?
            }
            let dd = value / peak - 1.0;
            if dd < worst.0 {
                worst = (dd, peak_day, p.date(d)?)
            }
            if d == z && (value / wealth - 1.0 - x.gross + fee).abs() > 1e-8 {
                return None;
            }
        }
        wealth *= 1.0 + x.gross - fee;
    }
    Some(worst)
}
// Half invested when fewer than 40% of observed six-month returns are positive.
fn breadth(p: &Panel, entry: NaiveDate) -> Option<f64> {
    let d = p.day_on_or_after(entry)?.checked_sub(1)?;
    let stocks = rotation::universe(p, d, &RotationConfig::recommended().universe);
    let returns: Vec<_> = stocks
        .into_iter()
        .filter_map(|s| p.momentum(s, d, 6 * MONTH, 0))
        .collect();
    if returns.is_empty() {
        return None;
    }
    Some(
        if returns.iter().filter(|&&r| r > 0.).count() * 5 < returns.len() * 2 {
            0.5
        } else {
            1.0
        },
    )
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let p = Panel::from_csv(&std::fs::read_to_string("data/daily_nse_2008.csv")?)?;
    let current = MomentumLowVol::new(Default::default())?;
    let plain = Momentum::new(Default::default())?;
    let models: [Option<&dyn Ranker>; 7] = [
        Some(&current),
        Some(&plain),
        Some(&Factor::Scaled),
        Some(&Factor::Downside),
        Some(&Factor::LowRisk),
        Some(&Factor::NearHigh),
        None,
    ];
    let start = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "2011-01-01".to_string())
        .parse::<NaiveDate>()?;
    println!(
        "model,entry,exit,months,cagr_pct,sharpe,monthly_dd_pct,daily_dd_pct,peak,trough,turns,cagr_double_cost_pct,through_2017_pct,2018_2021_pct,2022_end_pct,min_positions,below_full_months"
    );
    for (i, model) in models.into_iter().enumerate() {
        let b = backtest(
            &p,
            model,
            &RotationConfig::recommended(),
            start,
            *p.dates().last().ok_or("empty")?,
            None,
        )?;
        for defensive in [false, true] {
            if defensive && i != 0 {
                continue;
            }
            let mut b = b.clone();
            let mut previous: f64 = 0.;
            let mut weights = Vec::new();
            for x in &mut b.periods {
                let w = if x.holdings.is_empty() {
                    0.0
                } else if defensive {
                    breadth(&p, x.entry).ok_or("missing breadth")?
                } else {
                    1.0
                };
                if defensive {
                    // Charge round-trip fees on replacements and half that on exposure changes.
                    x.turnover = previous.min(w) * x.turnover + (previous - w).abs() / 2.;
                    if previous == 0.0 {
                        x.turnover = w
                    }
                    x.gross *= w;
                }
                weights.push(w);
                previous = w;
            }
            let s = b.summary();
            let (dd, peak, trough) =
                daily_dd(&p, &b, &weights).ok_or("daily reconciliation failed")?;
            let mut stress = b.clone();
            stress.cost_bps *= 2.0;
            print!(
                "{},{},{},{},{:.2},{:.2},{:.2},{:.2},{},{},{:.2},{:.2}",
                if defensive {
                    "Breadth overlay"
                } else {
                    model.map_or("Equal weight", Ranker::name)
                },
                b.periods.first().ok_or("empty")?.entry,
                b.periods.last().ok_or("empty")?.exit,
                s.periods,
                s.cagr * 100.,
                s.sharpe,
                -s.max_drawdown * 100.,
                dd * 100.,
                peak,
                trough,
                s.turnover_per_year,
                stress.summary().cagr * 100.
            );
            for (start, end) in [
                ("2010-01-01", "2018-01-01"),
                ("2018-01-01", "2022-01-01"),
                ("2022-01-01", "2100-01-01"),
            ] {
                let (a, z): (NaiveDate, NaiveDate) = (start.parse()?, end.parse()?);
                let mut slice = b.clone();
                slice.periods.retain(|x| x.entry >= a && x.entry < z);
                print!(",{:.2}", slice.summary().cagr * 100.);
            }
            println!(
                ",{},{}",
                b.periods
                    .iter()
                    .map(|x| x.holdings.len())
                    .min()
                    .unwrap_or_default(),
                weights.iter().filter(|&&w| w < 1.).count()
            );
        }
    }
    Ok(())
}
