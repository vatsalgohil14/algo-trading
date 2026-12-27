//! Summarize the India rotation study's monthly CSV.
use chrono::{Datelike, NaiveDate};
use clap::Parser;
use rand::{Rng, SeedableRng, rngs::StdRng};
use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf};

type Error = Box<dyn std::error::Error>;

#[derive(Debug, Parser)]
struct Args {
    #[arg(default_value = "india-monthly.csv")]
    input: PathBuf,
    #[arg(long, default_value = ".")]
    out: PathBuf,
}

#[derive(Debug, Deserialize)]
struct Monthly {
    model: String,
    entry: NaiveDate,
    exit: NaiveDate,
    net: f64,
    stress: f64,
    turnover: f64,
    drawdown: f64,
    broken: u32,
    missing: u32,
    peak: NaiveDate,
    trough: NaiveDate,
}

fn years(rows: &[Monthly]) -> Result<f64, Error> {
    let first = rows.first().ok_or("empty reporting period")?;
    let last = rows.last().ok_or("empty reporting period")?;
    let duration = (last.exit - first.entry).num_days() as f64 / 365.25;
    if duration <= 0. {
        return Err("invalid reporting dates".into());
    }
    Ok(duration)
}

fn cagr(rows: &[Monthly], value: impl Fn(&Monthly) -> f64) -> Result<f64, Error> {
    let total = rows.iter().map(|r| value(r).ln_1p()).sum::<f64>();
    if !total.is_finite() {
        return Err("invalid compounded returns".into());
    }
    Ok((total / years(rows)?).exp_m1())
}

fn paired(rows: &[Monthly], reference: &[Monthly]) -> Result<[f64; 3], Error> {
    if rows.len() != reference.len()
        || rows.len() < 6
        || rows
            .iter()
            .zip(reference)
            .any(|(a, b)| (a.entry, a.exit) != (b.entry, b.exit))
    {
        return Err("benchmark periods do not match".into());
    }
    let differences: Vec<_> = rows
        .iter()
        .zip(reference)
        .map(|(a, b)| a.net.ln_1p() - b.net.ln_1p())
        .collect();
    let blocks: Vec<_> = (0..differences.len())
        .map(|index| differences.iter().cycle().skip(index).take(6).sum::<f64>())
        .collect();
    let mut rng = StdRng::seed_from_u64(113);
    let factor = 100. / years(rows)?;
    let mut sample = Vec::new();
    for _ in 0..5000 {
        let mut value = 0.;
        for _ in 0..differences.len() / 6 {
            value += blocks
                .get(rng.random_range(0..blocks.len()))
                .ok_or("sample block")?;
        }
        value += differences
            .iter()
            .cycle()
            .skip(rng.random_range(0..differences.len()))
            .take(differences.len() % 6)
            .sum::<f64>();
        sample.push(value * factor);
    }
    sample.sort_by(f64::total_cmp);
    Ok([
        differences.iter().sum::<f64>() * factor,
        *sample.get(125).ok_or("sample lower")?,
        *sample.get(4874).ok_or("sample upper")?,
    ])
}

fn main() -> Result<(), Error> {
    let args = Args::parse();
    let mut groups = BTreeMap::<String, Vec<Monthly>>::new();
    for row in csv::Reader::from_path(args.input)?.deserialize::<Monthly>() {
        let row = row?;
        if !row.net.is_finite() || row.net <= -1. || row.missing > row.broken {
            return Err("invalid monthly performance".into());
        }
        groups.entry(row.model.clone()).or_default().push(row);
    }
    let baseline = groups
        .get("momentum_low_vol_30")
        .ok_or("missing baseline")?;
    std::fs::create_dir_all(&args.out)?;
    let mut summary = csv::Writer::from_path(args.out.join("india-summary.csv"))?;
    let mut robust = csv::Writer::from_path(args.out.join("india-robustness.csv"))?;
    summary.write_record("model,cagr_pct,stress_pct,sharpe,max_dd_pct,turns_per_year,2011_17_pct,2018_21_pct,2022_end_pct,log_edge_pp,lower95,upper95,broken_incl_missing,missing_entry,peak,trough".split(','))?;
    robust.write_record("model,winning_36m_windows_vs_current30,total_windows,post_2021_wins_monthly,post_2021_months,break_stress_cagr_pct,log_edge_vs_current30_pp,lower95,upper95".split(','))?;
    for (name, rows) in &groups {
        let holding_count = name.rsplit_once('_').ok_or("portfolio count missing")?.1;
        let reference = groups
            .get(&format!(
                "momentum_low_vol_{}",
                if holding_count == "10" {
                    "30"
                } else {
                    holding_count
                }
            ))
            .ok_or("missing matched benchmark")?;
        let [edge, lower, upper] = paired(rows, reference)?;
        let total_years = years(rows)?;
        let last = rows.last().ok_or("empty portfolio")?;
        let n = rows.len() as f64;
        let mean = rows.iter().map(|r| r.net).sum::<f64>() / n;
        let sd = (rows.iter().map(|r| (r.net - mean).powi(2)).sum::<f64>() / (n - 1.)).sqrt();
        let mut metrics = vec![
            100. * cagr(rows, |r| r.net)?,
            100. * cagr(rows, |r| r.stress)?,
            mean / sd * (n / total_years).sqrt(),
            last.drawdown * 100.,
            rows.iter().map(|r| r.turnover).sum::<f64>() / total_years,
        ];
        for (start, end) in [(2011, 2018), (2018, 2022), (2022, 2027)] {
            let first = rows.partition_point(|r| r.entry.year() < start);
            let last = rows.partition_point(|r| r.entry.year() < end);
            metrics
                .push(100. * cagr(rows.get(first..last).ok_or("invalid subperiod")?, |r| r.net)?);
        }
        metrics.extend([edge, lower, upper]);
        let mut record = vec![name.clone()];
        record.extend(metrics.iter().map(|value| format!("{value:.2}")));
        record.extend([
            rows.iter().map(|r| r.broken).sum::<u32>().to_string(),
            rows.iter().map(|r| r.missing).sum::<u32>().to_string(),
            last.peak.to_string(),
            last.trough.to_string(),
        ]);
        summary.write_record(record)?;
        let mut wins = 0;
        for (actual, other) in rows.windows(36).zip(baseline.windows(36)) {
            wins += usize::from(cagr(actual, |r| r.net)? > cagr(other, |r| r.net)?);
        }
        let recent: Vec<_> = rows
            .iter()
            .zip(baseline)
            .filter(|(a, _)| a.entry.year() >= 2022)
            .collect();
        let count = holding_count.parse::<f64>()?;
        if count <= 0. {
            return Err("portfolio size must be positive".into());
        }
        let stress = 100.
            * cagr(rows, |r| {
                r.net - 0.5 * f64::from(r.broken - r.missing) / count
            })?;
        let [edge, lower, upper] = paired(rows, baseline)?;
        robust.serialize((
            name,
            wins,
            rows.windows(36).len(),
            recent.iter().filter(|(a, b)| a.net > b.net).count(),
            recent.len(),
            format!("{stress:.2}"),
            format!("{edge:.2}"),
            format!("{lower:.2}"),
            format!("{upper:.2}"),
        ))?;
    }
    summary.flush()?;
    robust.flush()?;
    Ok(())
}
