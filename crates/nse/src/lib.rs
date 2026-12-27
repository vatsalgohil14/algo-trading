//! Offline NSE report readers. Each file is validated before any row is published.
pub mod bhav;
pub mod financials;
use chrono::NaiveDate;
use csv::{ReaderBuilder, StringRecord, Trim};
use std::collections::HashSet;

pub type Error = Box<dyn std::error::Error>;

#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Financial {
        published: chrono::DateTime<chrono::Utc>,
        exchange: String,
        filing_id: String,
        isin: String,
        symbol: String,
        scope: String,
        start: Option<NaiveDate>,
        end: NaiveDate,
        metric: String,
        unit: String,
        amount: f64,
    },
    Delivery {
        symbol: String,
        series: String,
        traded: i64,
        delivered: i64,
        pct: f64,
    },
    Index {
        name: String,
        close: f64,
    },
    Sector {
        series: String,
        symbol: String,
        isin: String,
        industry: String,
    },
    Action {
        symbol: String,
        series: String,
        purpose: String,
        ex: Option<NaiveDate>,
        record: Option<NaiveDate>,
        line: i32,
    },
}

fn field(r: &StringRecord, i: usize) -> Result<&str, Error> {
    Ok(r.get(i).ok_or("short row")?.trim())
}
fn required(r: &StringRecord, i: usize) -> Result<String, Error> {
    let v = field(r, i)?;
    if v.is_empty() {
        return Err("empty required field".into());
    }
    Ok(v.to_owned())
}
fn date(s: &str) -> Result<Option<NaiveDate>, Error> {
    if matches!(s, "" | "-") {
        return Ok(None);
    }
    let fmt = if s.contains('/') {
        "%d/%m/%Y"
    } else if s.as_bytes().get(2) == Some(&b'-') {
        "%d-%m-%Y"
    } else {
        "%Y-%m-%d"
    };
    Ok(Some(NaiveDate::parse_from_str(s, fmt)?))
}

pub fn delivery(day: NaiveDate, input: &[u8]) -> Result<Vec<Row>, Error> {
    let mut lines = input.splitn(5, |&c| c == b'\n');
    let meta = std::str::from_utf8(lines.nth(1).ok_or("no MTO header")?)?;
    let mut parts = meta.trim().split(',');
    if parts.next() != Some("10")
        || parts.next() != Some("MTO")
        || parts.next() != Some(&day.format("%d%m%Y").to_string())
    {
        return Err("MTO date or format mismatch".into());
    }
    let expected = parts.next().ok_or("no delivered total")?.parse::<i64>()?;
    let count = parts.next().ok_or("no count")?.parse::<usize>()?;
    let data = lines.nth(2).ok_or("missing MTO body")?;
    let mut csv = ReaderBuilder::new()
        .trim(Trim::All)
        .has_headers(false)
        .from_reader(data);
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut total = 0;
    let mut sum = 0_i64;
    let mut extra_x2 = false;
    for rec in csv.records() {
        let r = rec?;
        if field(&r, 0)? != "20" || r.len() != 7 {
            return Err("invalid delivery record".into());
        }
        total += 1;
        let series = field(&r, 3)?;
        let delivered = field(&r, 5)?.parse::<i64>()?;
        sum = sum.checked_add(delivered).ok_or("delivery overflow")?;
        // This file includes one X2 instrument absent from both header totals.
        // Require the exact row and exact discrepancy. It never enters the EQ/BE set.
        if series == "X2"
            && day == NaiveDate::from_ymd_opt(2018, 10, 12).ok_or("date")?
            && field(&r, 2)? == "IBVENTURES"
            && delivered == 191918
        {
            extra_x2 = true;
        }
        if !matches!(series, "EQ" | "BE") {
            continue;
        }
        let symbol = required(&r, 2)?;
        let traded = field(&r, 4)?.parse::<i64>()?;
        let pct = field(&r, 6)?.parse::<f64>()?;
        if traded <= 0
            || !(0..=traded).contains(&delivered)
            || !(0.0..=100.).contains(&pct)
            || (100. * delivered as f64 / traded as f64 - pct).abs() > 0.010001
            || !seen.insert((symbol.clone(), series.to_owned()))
        {
            return Err(format!("bad or duplicate delivery row {symbol}").into());
        }
        rows.push(Row::Delivery {
            symbol,
            series: series.into(),
            traded,
            delivered,
            pct,
        });
    }
    let reconciled =
        extra_x2 && total == 1740 && count == 1739 && sum == 459250553 && expected == 459058635;
    if (!reconciled && (count != total || sum != expected)) || rows.is_empty() {
        return Err(format!(
            "expected {count} MTO rows and {expected} delivered, read {total} and {sum}, {} eligible",
            rows.len()
        )
        .into());
    }
    Ok(rows)
}

/// Three date labels are month-first, verified against independent PR/PD reports.
pub fn index_date_format(date: NaiveDate) -> &'static str {
    use chrono::Datelike;
    if matches!(
        (date.year(), date.month(), date.day()),
        (2023, 4, 6 | 10 | 11)
    ) {
        "%m-%d-%Y"
    } else {
        "%d-%m-%Y"
    }
}

pub fn report(kind: &str, day: NaiveDate, input: &[u8]) -> Result<Vec<Row>, Error> {
    if kind == "delivery" {
        return delivery(day, input);
    }
    let mut csv = ReaderBuilder::new()
        .trim(Trim::All)
        .flexible(true)
        .from_reader(input);
    let hdr = csv.headers()?.clone();
    let col = |s: &str| {
        hdr.iter()
            .position(|v| v.eq_ignore_ascii_case(s))
            .ok_or_else(|| format!("missing {s}"))
    };
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for (i, rec) in csv.records().enumerate() {
        let r = rec?;
        match kind {
            "financials" => {
                let text = |key| -> Result<String, Error> { required(&r, col(key)?) };
                let published =
                    chrono::DateTime::parse_from_rfc3339(&text("published_at")?)?.to_utc();
                let start = date(field(&r, col("period_start")?)?)?;
                let end = text("period_end")?.parse::<NaiveDate>()?;
                let amount = text("amount")?.parse::<f64>()?;
                let isin = text("isin")?;
                let exchange = text("exchange")?;
                let filing_id = text("filing_id")?;
                if (published + chrono::TimeDelta::minutes(330)).date_naive() != day
                    || end > day
                    || start.is_some_and(|s| s > end)
                    || !amount.is_finite()
                    || isin.len() != 12
                    || !matches!(exchange.as_str(), "NSE" | "BSE")
                    || filing_id.len() != 64
                {
                    return Err("invalid filing metadata".into());
                }
                rows.push(Row::Financial {
                    published,
                    exchange,
                    filing_id,
                    isin,
                    symbol: text("symbol")?,
                    scope: text("scope")?,
                    start,
                    end,
                    metric: text("metric")?,
                    unit: text("unit")?,
                    amount,
                });
            }
            "indices" => {
                let name = match field(&r, col("Index Name")?)?.to_ascii_lowercase().as_str() {
                    "nifty 50" | "cnx nifty" | "nifty" => "NIFTY 50",
                    "nifty 500" | "cnx 500" => "NIFTY 500",
                    "india vix" => "INDIA VIX",
                    _ => continue,
                };
                let fmt = index_date_format(day);
                if NaiveDate::parse_from_str(field(&r, col("Index Date")?)?, fmt)? != day {
                    return Err("index date mismatch".into());
                }
                let close = field(&r, col("Closing Index Value")?)?.parse::<f64>()?;
                if !close.is_finite() || close <= 0. || !seen.insert(name.to_string()) {
                    return Err("invalid or duplicate index".into());
                }
                rows.push(Row::Index {
                    name: name.into(),
                    close,
                });
            }
            "sectors" => {
                let isin = required(&r, col("ISIN Code")?)?;
                if isin.len() != 12 || !seen.insert(isin.clone()) {
                    return Err(format!("invalid or duplicate ISIN {isin}").into());
                }
                rows.push(Row::Sector {
                    series: required(&r, col("Series")?)?,
                    isin,
                    symbol: required(&r, col("Symbol")?)?,
                    industry: required(&r, col("Industry")?)?,
                });
            }
            "actions" => {
                let series = field(&r, col("SERIES")?)?;
                if !matches!(series, "EQ" | "BE") {
                    continue;
                }
                if r.len() < hdr.len() || col("PURPOSE")? + 1 != hdr.len() {
                    return Err(format!("unexpected action width at {}", i + 2).into());
                }
                rows.push(Row::Action {
                    symbol: required(&r, col("SYMBOL")?)?,
                    series: series.into(),
                    // Some historical notices contain an unquoted comma inside the final field.
                    purpose: r.iter().skip(col("PURPOSE")?).collect::<Vec<_>>().join(","),
                    ex: date(field(&r, col("EX_DT")?)?)?,
                    record: date(field(&r, col("RECORD_DT")?)?)?,
                    line: (i + 2).try_into()?,
                });
            }
            _ => return Err("unrecognized report".into()),
        }
    }
    if rows.is_empty() {
        return Err("empty report".into());
    }
    Ok(rows)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delivery_checks_date_count_and_ratio() -> Result<(), Error> {
        let day = "2024-06-03".parse()?;
        let s = "title\n10,MTO,03062024,4,0001\ninfo\nheader\n20,1,ABC,EQ,10,4,40.00\n";
        assert_eq!(delivery(day, s.as_bytes())?.len(), 1);
        for bad in ["03062024", "0001", "40.00"] {
            assert!(delivery(day, s.replace(bad, "22").as_bytes()).is_err());
        }
        Ok(())
    }
    #[test]
    fn dates_and_missing_fields() -> Result<(), Error> {
        assert_eq!(date("03/06/2024")?, date("2024-06-03")?);
        assert_eq!(date("03-06-2024")?, date("2024-06-03")?);
        assert_eq!(date("")?, None);
        assert!(date("32/13/2024").is_err());
        Ok(())
    }

    #[test]
    fn uses_the_archive_day_and_legacy_names() -> Result<(), Error> {
        let header = "Index Name,Index Date,Closing Index Value\n";
        let data = format!(
            "{header}CNX Nifty,01-01-2015,8284\nCNX 500,01-01-2015,6786.1\nIndia VIX,01-01-2015,15.03"
        );
        assert_eq!(
            report("indices", "2015-01-01".parse()?, data.as_bytes())?.len(),
            3
        );
        assert!(report("indices", "2015-01-02".parse()?, data.as_bytes()).is_err());
        let april = format!("{header}Nifty 50,04-11-2023,17722.3");
        assert!(report("indices", "2023-04-11".parse()?, april.as_bytes()).is_ok());
        Ok(())
    }

    #[test]
    fn preserves_action_text_and_dates() -> Result<(), Error> {
        let data=b"SERIES,SYMBOL,RECORD_DT,EX_DT,PURPOSE\nBE,ABC,23/08/2024,2024-08-23,DIV - RS 2,50 PER SH";
        let result = report("actions", "2024-08-21".parse()?, data)?;
        assert_eq!(
            result,
            vec![Row::Action {
                series: "BE".into(),
                symbol: "ABC".into(),
                purpose: "DIV - RS 2,50 PER SH".into(),
                record: date("2024-08-23")?,
                ex: date("2024-08-23")?,
                line: 2
            }]
        );
        Ok(())
    }

    #[test]
    fn requires_unambiguous_snapshot_ids() -> Result<(), Error> {
        let data = b"Symbol,Industry,ISIN Code,Series\nA,Services,INE000000001,EQ\nB,Services,INE000000001,EQ";
        assert!(report("sectors", "2026-12-27".parse()?, data).is_err());
        Ok(())
    }

    #[test]
    fn filing_cannot_be_imported_before_publication() -> Result<(), Error> {
        let data = format!(
            "published_at,exchange,filing_id,isin,symbol,scope,period_start,period_end,metric,unit,amount\n2025-05-01T14:00:00+05:30,NSE,{},INE000000001,A,Standalone,2025-01-01,2025-03-31,RevenueFromOperations,INR,42",
            "a".repeat(64)
        );
        assert!(report("financials", "2025-03-31".parse()?, data.as_bytes()).is_err());
        assert!(report("financials", "2025-05-01".parse()?, data.as_bytes()).is_ok());
        Ok(())
    }
}
