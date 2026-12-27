//! Read selected metrics from NSE's legacy quarterly HTML reports.
use super::xbrl;
use crate::{Error, Row};
use chrono::{DateTime, NaiveDate, Utc};
use scraper::{ElementRef, Html, Selector};

#[derive(Debug)]
pub struct Publication<'a> {
    pub published: DateTime<Utc>,
    pub symbol: &'a str,
    pub isin: &'a str,
    pub scope: &'a str,
    pub start: NaiveDate,
    pub end: NaiveDate,
}

fn compact(element: ElementRef<'_>) -> String {
    element
        .text()
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
}

fn read_amount(value: &str) -> Result<Option<f64>, Error> {
    if matches!(value, "" | "-" | "NA" | "N.A.") {
        return Ok(None);
    }
    let plain = value.replace(',', "");
    let number = match plain
        .strip_prefix('(')
        .and_then(|text| text.strip_suffix(')'))
    {
        Some(text) => -text.trim().parse::<f64>()?,
        None => plain.parse::<f64>()?,
    };
    if !number.is_finite() {
        return Err("nonfinite amount in legacy report".into());
    }
    Ok(Some(number))
}

pub fn filing(bytes: &[u8], publication: &Publication<'_>) -> Result<Vec<Row>, Error> {
    let html = std::str::from_utf8(bytes)?;
    let doc = Html::parse_document(html);
    let select =
        |value| Selector::parse(value).map_err(|error| format!("selector error: {error:?}"));
    let row_selector = select("tr")?;
    let non_bank = doc
        .select(&select(".header3")?)
        .any(|element| compact(element) == "Non Banking");
    if !non_bank {
        return Err("unsupported legacy result format".into());
    }
    let rows: Vec<Vec<String>> = doc
        .select(&row_selector)
        .map(|row| {
            row.child_elements()
                .filter(|cell| matches!(cell.value().name(), "td" | "th"))
                .map(compact)
                .collect()
        })
        .collect();
    let info = |name| {
        rows.iter()
            .flat_map(|row| row.windows(2))
            .find_map(|pair| match pair {
                [key, value] if key == name => Some(value.as_str()),
                _ => None,
            })
    };
    let scope = match (info("Consolidated / Non-Consolidated"), publication.scope) {
        (Some("Consolidated"), "Consolidated") => "Consolidated",
        (Some("Non-Consolidated"), "Non-Consolidated") => "Standalone",
        _ => return Err("legacy scope disagrees with NSE listing".into()),
    };
    let end = info("Period Ended").ok_or("legacy report has no period end")?;
    let day = (publication.published + chrono::TimeDelta::minutes(330)).date_naive();
    if NaiveDate::parse_from_str(end, "%d-%b-%Y")? != publication.end
        || publication.start > publication.end
        || publication.end > day
        || info("Symbol") != Some(publication.symbol)
        || info("Period") != Some("Quarterly")
        || info("Cumulative / Non-Cumulative") != Some("Non-Cumulative")
        || publication.isin.len() != 12
        || !publication.isin.starts_with("IN")
        || !publication
            .isin
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return Err("legacy quarterly period or ISIN failed validation".into());
    }
    let mut facts = Vec::new();
    let filing_id = xbrl::digest(bytes);
    let mut scale = None;
    let mut basic_eps = false;
    for row in &rows {
        match row.as_slice() {
            [description, amount] if description == "Description" => {
                // The legacy HTML money columns can use a different scale from EPS.
                scale = match amount.as_str() {
                    "Amount(Rs. in lakhs)" => Some(100_000.0),
                    "Amount(Rs. in crores)" => Some(10_000_000.0),
                    _ => None,
                };
                basic_eps = false;
            }
            [heading] => {
                basic_eps =
                    heading == "Earnings per share (after extraordinary items) (not annualised):"
            }
            [label, value] if scale.is_some() => {
                let (metric, unit, multiplier) = match label.as_str() {
                    "Total income from operations (net) ( a + b)" => (
                        "LegacyIncomeFromOperationsNet",
                        "INR",
                        scale.unwrap_or_default(),
                    ),
                    "Net Profit / (Loss) for the period" => {
                        ("LegacyNetProfitForPeriod", "INR", scale.unwrap_or_default())
                    }
                    "Net Profit / (Loss) after taxes, minority interest and share of profit / (loss) of associates" => {
                        (
                            "LegacyNetProfitAfterMinorityInterestAndAssociates",
                            "INR",
                            scale.unwrap_or_default(),
                        )
                    }
                    "Profit / (Loss) from ordinary activities before tax" => (
                        "LegacyProfitFromOrdinaryActivitiesBeforeTax",
                        "INR",
                        scale.unwrap_or_default(),
                    ),
                    "Finance costs" => ("FinanceCosts", "INR", scale.unwrap_or_default()),
                    "(a) Basic" if basic_eps => {
                        ("LegacyBasicEPSAfterExtraordinaryItems", "INR/shares", 1.)
                    }
                    _ => continue,
                };
                let Some(amount) = read_amount(value)? else {
                    continue;
                };
                if facts
                    .iter()
                    .any(|row| matches!(row, Row::Financial { metric: name, .. } if name == metric))
                {
                    return Err(format!("duplicate legacy metric {metric}").into());
                }
                facts.push(Row::Financial {
                    published: publication.published,
                    exchange: "NSE".into(),
                    filing_id: filing_id.clone(),
                    isin: publication.isin.into(),
                    symbol: publication.symbol.into(),
                    scope: scope.into(),
                    start: Some(publication.start),
                    end: publication.end,
                    metric: metric.into(),
                    unit: unit.into(),
                    amount: amount * multiplier,
                });
            }
            _ => (),
        }
    }
    if facts.is_empty() {
        return Err(
            "legacy quarterly report has no supported metrics with recognized units".into(),
        );
    }
    Ok(facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_legacy_money_without_scaling_eps() -> Result<(), Error> {
        let html = br#"<div class="header3">Non Banking</div><table>
<tr><td>Symbol</td><td>RELIANCE</td><td>Period</td><td>Quarterly</td></tr>
<tr><td>Period Ended</td><td>31-Dec-2014</td><td>Cumulative / Non-Cumulative</td><td>Non-Cumulative</td></tr>
<tr><td>Consolidated / Non-Consolidated</td><td>Consolidated</td></tr>
<tr><td>Description</td><td>Amount(Rs. in lakhs)</td></tr>
<tr><td>Total income from operations (net) ( a + b)</td><td>1,000.50</td></tr>
<tr><td colspan="2">Earnings per share (after extraordinary items) (not annualised):</td></tr>
<tr><td>(a) Basic</td><td>17.86</td></tr></table>"#;
        let mut metadata = Publication {
            published: "2015-01-19T06:15:02Z".parse()?,
            symbol: "RELIANCE",
            isin: "INE002A01018",
            scope: "Consolidated",
            start: "2014-10-01".parse()?,
            end: "2014-12-31".parse()?,
        };
        let rows = filing(html, &metadata)?;
        assert!(
            rows.iter()
                .any(|row| matches!(row, Row::Financial { amount, unit, .. }
            if *amount == 100_050_000. && unit == "INR"))
        );
        assert!(
            rows.iter()
                .any(|row| matches!(row, Row::Financial { amount, unit, .. }
            if *amount == 17.86 && unit == "INR/shares"))
        );
        metadata.symbol = "ANOTHER";
        assert!(filing(html, &metadata).is_err());
        Ok(())
    }
}
