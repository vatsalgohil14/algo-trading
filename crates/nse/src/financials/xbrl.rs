//! Extract comparable, undimensioned Ind AS facts from original filings.
use crate::{Error, Row};
use chrono::{DateTime, NaiveDate, Utc};
use roxmltree::{Document, Node};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};

const XBRL: &str = "http://www.xbrl.org/2003/instance";
const METRICS: &[&str] = &[
    "RevenueFromOperations",
    "ProfitBeforeTax",
    "ProfitLossForPeriod",
    "FinanceCosts",
    "BorrowingsCurrent",
    "BorrowingsNoncurrent",
    "Equity",
    "Assets",
    "CashFlowsFromUsedInOperatingActivities",
    "BasicEarningsLossPerShareFromContinuingAndDiscontinuedOperations",
    "BasicEarningsLossPerShareFromContinuingOperations",
];

type Period = (Option<NaiveDate>, NaiveDate);

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn tag<'a>(node: Node<'a, 'a>) -> &'a str {
    node.tag_name().name()
}

fn content<'a>(node: Node<'a, 'a>) -> Option<&'a str> {
    node.text().map(str::trim).filter(|text| !text.is_empty())
}

fn label<'a>(root: Node<'a, 'a>, name: &str) -> Result<Option<&'a str>, Error> {
    let mut values = root
        .children()
        .filter(|node| node.is_element() && tag(*node) == name)
        .filter_map(content);
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.any(|other| other != value) {
        return Err(format!("ambiguous {name}").into());
    }
    Ok(Some(value))
}

fn date(node: Node<'_, '_>, name: &str) -> Result<Option<NaiveDate>, Error> {
    node.children()
        .find(|child| child.is_element() && tag(*child) == name)
        .and_then(content)
        .map(|text| text.parse::<NaiveDate>().map_err(Into::into))
        .transpose()
}

fn periods<'a>(root: Node<'a, 'a>) -> Result<HashMap<&'a str, Period>, Error> {
    let mut periods = HashMap::new();
    for context in root
        .children()
        .filter(|node| node.has_tag_name((XBRL, "context")))
    {
        if context.descendants().any(|node| {
            node.is_element()
                && matches!(
                    tag(node),
                    "explicitMember" | "typedMember" | "scenario" | "segment"
                )
        }) {
            continue;
        }
        let id = context.attribute("id").ok_or("XBRL context has no ID")?;
        let period = context
            .children()
            .find(|node| node.has_tag_name((XBRL, "period")))
            .ok_or("XBRL context has no period")?;
        let end = date(period, "endDate")?
            .or(date(period, "instant")?)
            .ok_or("missing end date")?;
        let mut start = date(period, "startDate")?;
        if start.is_some() {
            // Legacy filings sometimes repeat the quarter dates in a YTD context.
            // The issuer's explicitly tagged dates distinguish those periods.
            let mut reporting_dates = HashMap::new();
            for node in root
                .children()
                .filter(|node| node.attribute("contextRef") == Some(id))
            {
                let name = tag(node);
                if matches!(
                    name,
                    "DateOfStartOfReportingPeriod" | "DateOfEndOfReportingPeriod"
                ) {
                    let value = content(node)
                        .ok_or("empty reporting date")?
                        .parse::<NaiveDate>()?;
                    if reporting_dates
                        .insert(name, value)
                        .is_some_and(|old| old != value)
                    {
                        return Err("conflicting reporting dates".into());
                    }
                }
            }
            if !reporting_dates.is_empty() {
                if reporting_dates.get("DateOfEndOfReportingPeriod") != Some(&end) {
                    return Err("inconsistent reporting end date".into());
                }
                start = Some(
                    *reporting_dates
                        .get("DateOfStartOfReportingPeriod")
                        .ok_or("missing reporting start date")?,
                );
            }
        }
        if start.is_some_and(|day| day > end) || periods.insert(id, (start, end)).is_some() {
            return Err("invalid or duplicate XBRL period".into());
        }
    }
    Ok(periods)
}

/// Uses an optional official NSE identifier for legacy XML without an ISIN.
pub fn filing(
    bytes: &[u8],
    published: DateTime<Utc>,
    exchange: &str,
    expected_isin: Option<&str>,
    expected_symbol: Option<&str>,
) -> Result<Vec<Row>, Error> {
    let document = Document::parse(std::str::from_utf8(bytes)?)?;
    let root = document.root_element();
    if !root.has_tag_name((XBRL, "xbrl")) {
        return Err("expected an XBRL instance".into());
    }
    let symbol = label(root, "Symbol")?.ok_or("filing has no symbol")?;
    let scope =
        label(root, "NatureOfReportStandaloneConsolidated")?.ok_or("filing has no scope")?;
    let isin = label(root, "ISIN")?
        .or(expected_isin)
        .ok_or("filing has no ISIN")?;
    if !isin.starts_with("IN")
        || isin.len() != 12
        || !isin
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        || expected_isin.is_some_and(|expected| expected != isin)
        || expected_symbol.is_some_and(|expected| expected != symbol)
        || !matches!(scope, "Standalone" | "Consolidated")
        || !matches!(exchange, "NSE" | "BSE")
    {
        return Err("inconsistent filing identity or scope".into());
    }

    let periods = periods(root)?;
    let units: HashMap<_, _> = root
        .children()
        .filter(|node| node.has_tag_name((XBRL, "unit")))
        .filter_map(|node| {
            let id = node.attribute("id")?;
            let mut measures = node
                .descendants()
                .filter(|child| child.has_tag_name((XBRL, "measure")))
                .filter_map(content)
                .map(|text| text.rsplit(':').next().unwrap_or(text));
            let unit = match (measures.next(), measures.next(), measures.next()) {
                (Some("INR"), None, None) => "INR",
                (Some("INR"), Some("shares"), None) => "INR/shares",
                _ => return None,
            };
            Some((id, unit))
        })
        .collect();
    let mut facts = BTreeMap::new();
    let available_day = (published + chrono::TimeDelta::minutes(330)).date_naive();
    for node in root.children().filter(Node::is_element) {
        let metric = tag(node);
        if !METRICS.contains(&metric) {
            continue;
        }
        let (Some(&(start, end)), Some(value)) = (
            node.attribute("contextRef").and_then(|id| periods.get(id)),
            content(node),
        ) else {
            continue;
        };
        let unit = if metric.contains("PerShare") {
            "INR/shares"
        } else {
            "INR"
        };
        if node.attribute("unitRef").and_then(|id| units.get(id)) != Some(&unit) {
            return Err(format!("unexpected unit for {metric}").into());
        }
        let amount: f64 = value.parse()?;
        if !amount.is_finite() || end > available_day {
            return Err(format!("invalid {metric} value or period").into());
        }
        if facts
            .insert((start, end, metric, unit), amount)
            .is_some_and(|old| old != amount)
        {
            return Err(format!("conflicting {metric} for period ending {end}").into());
        }
    }
    if facts.is_empty() {
        return Err("no recognized Ind AS facts".into());
    }
    let filing_id = digest(bytes);
    Ok(facts
        .into_iter()
        .map(|((start, end, metric, unit), amount)| Row::Financial {
            published,
            exchange: exchange.into(),
            filing_id: filing_id.clone(),
            isin: isin.into(),
            symbol: symbol.into(),
            scope: scope.into(),
            start,
            end,
            metric: metric.into(),
            unit: unit.into(),
            amount,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_reported_ytd_start_and_retains_quarter() -> Result<(), Error> {
        let sample = br#"<xbrl xmlns="http://www.xbrl.org/2003/instance">
<Symbol>EXAMPLE</Symbol><ISIN>INE000000001</ISIN>
<NatureOfReportStandaloneConsolidated>Standalone</NatureOfReportStandaloneConsolidated>
<context id="q"><period><startDate>2024-01-01</startDate><endDate>2024-03-31</endDate></period></context>
<context id="y"><period><startDate>2024-01-01</startDate><endDate>2024-03-31</endDate></period></context>
<DateOfStartOfReportingPeriod contextRef="y">2023-04-01</DateOfStartOfReportingPeriod>
<DateOfEndOfReportingPeriod contextRef="y">2024-03-31</DateOfEndOfReportingPeriod>
<unit id="r"><measure>iso4217:INR</measure></unit>
<RevenueFromOperations unitRef="r" contextRef="q">200</RevenueFromOperations>
<RevenueFromOperations unitRef="r" contextRef="y">850</RevenueFromOperations></xbrl>"#;
        let rows = filing(sample, "2024-05-01T00:00:00Z".parse()?, "NSE", None, None)?;
        let [
            Row::Financial {
                start: ytd,
                amount: total,
                ..
            },
            Row::Financial {
                start: quarter,
                amount: revenue,
                ..
            },
        ] = rows.as_slice()
        else {
            return Err("expected two separate reporting periods".into());
        };
        assert_eq!((*ytd, *total), (Some("2023-04-01".parse()?), 850.));
        assert_eq!((*quarter, *revenue), (Some("2024-01-01".parse()?), 200.));
        assert!(filing(sample, "2024-03-20T00:00:00Z".parse()?, "NSE", None, None).is_err());
        Ok(())
    }
}
