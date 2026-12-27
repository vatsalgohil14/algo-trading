//! Estimate the size of a quarterly backfill without requesting filing documents.
use chrono::{Datelike, NaiveDate};
use nse::Error;
use reqwest::{Client, Url};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};
use tools::nse::http::{archive, fetch, make_client};

const CONSTITUENTS: &str = "https://archives.nseindia.com/content/indices/ind_nifty500list.csv";
const EQUITIES: &str = "https://archives.nseindia.com/content/equities/EQUITY_L.csv";

#[derive(Debug, Deserialize)]
struct Member {
    #[serde(rename = "Company Name")]
    name: String,
    #[serde(rename = "Industry")]
    industry: String,
    #[serde(rename = "Symbol")]
    symbol: String,
    #[serde(rename = "ISIN Code")]
    isin: String,
}

#[derive(Debug, Deserialize)]
struct Listing {
    #[serde(rename = "ISIN NUMBER")]
    isin: String,
    #[serde(rename = "DATE OF LISTING")]
    listed: String,
}

#[derive(Debug, Deserialize)]
struct ExistingFacts {
    dataset: Vec<(String, NaiveDate, NaiveDate)>,
}

fn quarter_ends(start: NaiveDate, through: NaiveDate) -> Result<Vec<NaiveDate>, Error> {
    if start > through {
        return Err("start must be on or before the coverage date".into());
    }
    Ok((start.year()..=through.year())
        .flat_map(|year| {
            [(3, 31), (6, 30), (9, 30), (12, 31)]
                .into_iter()
                .filter_map(move |(month, day)| NaiveDate::from_ymd_opt(year, month, day))
        })
        .filter(|day| (start..=through).contains(day))
        .collect())
}

async fn existing(client: &Client) -> Result<BTreeSet<(String, NaiveDate)>, Error> {
    let query = "SELECT DISTINCT isin, to_str(dateadd('m',330,period_start),'yyyy-MM-dd') period_from, \
        to_str(dateadd('m',330,period_end),'yyyy-MM-dd') period_to FROM exchange_financial_fact \
        WHERE exchange = 'NSE' AND period_start IS NOT NULL \
        AND metric IN ('RevenueFromOperations', 'ProfitLossForPeriod', 'LegacyIncomeFromOperationsNet', 'LegacyNetProfitForPeriod')";
    let facts: ExistingFacts = client
        .get("http://127.0.0.1:9000/exec")
        .query(&[("query", query)])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(facts
        .dataset
        .into_iter()
        .filter(|(_, from, to)| (80..=100).contains(&(*to - *from).num_days()))
        .map(|(isin, _, to)| (isin, to))
        .collect())
}

async fn read_or_fetch(client: &Client, path: &Path, url: &str) -> Result<Vec<u8>, Error> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fetch(client, Url::parse(url)?).await
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) async fn plan(
    root: &Path,
    start: NaiveDate,
    through: NaiveDate,
    out: Option<&Path>,
) -> Result<(), Error> {
    let snapshot = super::today();
    let directory = root.join("filing-plans").join(snapshot.to_string());
    let client = make_client()?;
    let member_path = directory.join("ind_nifty500list.csv");
    let listing_path = directory.join("EQUITY_L.csv");
    let member_csv = read_or_fetch(&client, &member_path, CONSTITUENTS).await?;
    let listings_csv = read_or_fetch(&client, &listing_path, EQUITIES).await?;
    let members: Vec<Member> = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(member_csv.as_slice())
        .deserialize()
        .collect::<Result<_, _>>()?;
    let ids: BTreeSet<_> = members.iter().map(|member| &member.isin).collect();
    if members.len() != 500
        || ids.len() != 500
        || ids
            .iter()
            .any(|isin| isin.len() != 12 || !isin.starts_with("IN"))
    {
        return Err(format!(
            "unexpected Nifty 500 list: {} rows, {} ISINs",
            members.len(),
            ids.len()
        )
        .into());
    }
    let mut listings = BTreeMap::new();
    for listing in csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(listings_csv.as_slice())
        .deserialize::<Listing>()
    {
        let listing = listing?;
        if ids.contains(&listing.isin) {
            let date = NaiveDate::parse_from_str(&listing.listed, "%d-%b-%Y")?;
            if listings
                .insert(listing.isin, date)
                .is_some_and(|old| old != date)
            {
                return Err("conflicting listing dates for a Nifty 500 ISIN".into());
            }
        }
    }
    if !member_path.exists() {
        archive(&member_path, &member_csv)?;
    }
    if !listing_path.exists() {
        archive(&listing_path, &listings_csv)?;
    }

    let ends = quarter_ends(start, through)?;
    let existing = existing(&Client::builder().timeout(Duration::from_secs(20)).build()?).await?;
    let default_out = directory.join(format!("scope-{start}-{through}.csv"));
    let mut writer = csv::Writer::from_path(out.unwrap_or(&default_out))?;
    writer.write_record([
        "snapshot_date",
        "company",
        "symbol",
        "isin",
        "industry",
        "listing_date",
        "estimated_company_quarters",
        "with_nse_revenue_or_profit",
        "estimated_uncovered_quarters",
    ])?;
    let (mut planned, mut covered, mut unknown) = (0, 0, 0);
    for member in members {
        let listing_date = listings.get(&member.isin).copied();
        if listing_date.is_none() {
            unknown += 1;
        }
        let quarters = ends
            .iter()
            .filter(|date| listing_date.is_none_or(|listed| **date >= listed));
        let count = quarters.clone().count();
        let found = quarters
            .filter(|date| existing.contains(&(member.isin.clone(), **date)))
            .count();
        planned += count;
        covered += found;
        writer.serialize((
            snapshot,
            member.name,
            member.symbol,
            member.isin,
            member.industry,
            listing_date,
            count,
            found,
            count - found,
        ))?;
    }
    writer.flush()?;
    let missing = planned - covered;
    println!(
        "Nifty 500 snapshot {snapshot}: 500 members, {unknown} without a matching listing date"
    );
    println!(
        "{start} through {through}: {} calendar quarters, {planned} estimated company-quarters, {covered} with an NSE revenue or profit fact",
        ends.len()
    );
    println!(
        "{missing} estimated gaps. At 1–2 filings per company-quarter and 2–5 seconds each, {:.1}–{:.1} serial transfer hours before metadata, retries and validation.",
        missing as f64 * 2. / 3600.,
        missing as f64 * 10. / 3600.
    );
    println!("Saved scope to {}", out.unwrap_or(&default_out).display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_completed_calendar_quarters() -> Result<(), Error> {
        let date = "2026-12-27".parse()?;
        let ends = quarter_ends("2020-01-01".parse()?, date)?;
        assert_eq!(ends.len(), 27);
        assert_eq!(ends.last(), Some(&"2026-09-30".parse()?));
        assert_eq!(quarter_ends("2022-01-01".parse()?, date)?.len(), 19);
        Ok(())
    }
}
