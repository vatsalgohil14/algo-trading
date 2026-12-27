use chrono::NaiveDate;
use nse::Error;
use reqwest::Client;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

type Counts = BTreeMap<(NaiveDate, String), u64>;

fn counts(
    rows: impl IntoIterator<Item = (String, NaiveDate, u64)>,
    start: NaiveDate,
    end: NaiveDate,
) -> Counts {
    let mut counts = BTreeMap::new();
    for (kind, date, count) in rows {
        if count > 0 && (start..=end).contains(&date) {
            *counts.entry((date, kind)).or_default() += count;
        }
    }
    counts
}

#[derive(Debug, serde::Deserialize)]
struct Dataset {
    dataset: Vec<(NaiveDate, u64)>,
}

pub(super) async fn audit(
    manifest: &Path,
    out: &Path,
    start: NaiveDate,
    end: NaiveDate,
) -> Result<(), Error> {
    let records = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_path(manifest)?
        .deserialize()
        .collect::<Result<Vec<(String, NaiveDate, u64)>, _>>()?;
    let include_financials = records.iter().any(|(kind, _, _)| kind == "financials");
    let expected = counts(records, start, end);
    if expected.is_empty() {
        return Err("empty import manifest".into());
    }
    let client = Client::builder().timeout(Duration::from_secs(60)).build()?;
    let tables = [
        ("indices", "nse_index_close"),
        ("delivery", "nse_delivery"),
        ("actions", "nse_action_notice"),
        ("sectors", "nse_industry_snapshot"),
        ("financials", "exchange_financial_fact"),
    ];
    let mut actual = Counts::new();
    for attempt in 0..10 {
        let mut rows = Vec::new();
        for (kind, table) in tables {
            if kind == "financials" && !include_financials {
                continue;
            }
            let sql =
                format!("select to_str(dateadd('m',330,ts),'yyyy-MM-dd') d,count() n from {table}");
            let dataset = client
                .get("http://127.0.0.1:9000/exec")
                .query(&[("query", &sql)])
                .send()
                .await?
                .error_for_status()?
                .json::<Dataset>()
                .await?;
            rows.extend(
                dataset
                    .dataset
                    .into_iter()
                    .map(|(date, count)| (kind.into(), date, count)),
            );
        }
        actual = counts(rows, start, end);
        if actual == expected {
            break;
        }
        if attempt < 9 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    if actual != expected {
        let difference = actual
            .keys()
            .chain(expected.keys())
            .find(|key| actual.get(*key) != expected.get(*key))
            .ok_or("audit mismatch")?;
        return Err(format!(
            "count mismatch for {difference:?}, expected {:?}, found {:?}",
            expected.get(difference),
            actual.get(difference)
        )
        .into());
    }
    let dates = actual
        .keys()
        .filter(|(_, kind)| matches!(kind.as_str(), "indices" | "delivery" | "actions"))
        .map(|(date, _)| *date)
        .collect::<BTreeSet<_>>();
    let mut writer = csv::Writer::from_path(out)?;
    writer.write_record([
        "report_date",
        "delivery_rows",
        "index_closes",
        "notice_rows",
        "flag",
    ])?;
    for date in dates {
        let mut flags = Vec::new();
        let count = |name: &str| {
            actual
                .get(&(date, name.into()))
                .copied()
                .unwrap_or_default()
        };
        let (delivery, indices, actions) = (count("delivery"), count("indices"), count("actions"));
        if delivery == 0 {
            flags.push("missing delivery");
        }
        if indices != 3 {
            flags.push("check indices");
        }
        if actions == 0 {
            flags.push("no notices");
        }
        writer.serialize((date, delivery, indices, actions, flags.join(" / ")))?;
    }
    writer.flush()?;
    for (kind, _) in tables {
        if kind == "financials" && !include_financials {
            continue;
        }
        let number: u64 = actual
            .iter()
            .filter(|((_, report), _)| report == kind)
            .map(|(_, count)| count)
            .sum();
        println!("{kind}: {number} rows");
    }
    Ok(())
}
