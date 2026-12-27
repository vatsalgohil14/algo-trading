use super::{Args, ist};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use nse::Error;
use reqwest::{Client, Url};
use serde::Deserialize;
use tools::nse::http::{archive, fetch, nse_https};

pub(super) const FEED: &str =
    "https://nsearchives.nseindia.com/content/RSS/Integrated_Filing_Financials.xml";
const LEGACY: &str = "https://www.nseindia.in/api/corporates-financial-results";
pub(super) const MIN_INTERVAL: u64 = 300;

#[derive(Debug, Eq, Hash, PartialEq)]
pub(super) struct Entry {
    pub(super) url: Url,
    pub(super) published: DateTime<Utc>,
    pub(super) isin: Option<String>,
    pub(super) symbol: Option<String>,
    pub(super) legacy_html: Option<LegacyHtml>,
}

#[derive(Debug, Eq, Hash, PartialEq)]
pub(super) struct LegacyHtml {
    pub(super) start: NaiveDate,
    pub(super) end: NaiveDate,
    pub(super) scope: String,
}

#[derive(Debug, Deserialize)]
struct LegacyResult {
    #[serde(rename = "broadCastDate")]
    published: String,
    xbrl: Option<String>,
    #[serde(rename = "resultDetailedDataLink")]
    html: Option<String>,
    #[serde(rename = "fromDate")]
    start: Option<String>,
    #[serde(rename = "toDate")]
    end: Option<String>,
    consolidated: Option<String>,
    isin: Option<String>,
    symbol: String,
}

fn nse_time(value: &str) -> Result<DateTime<Utc>, Error> {
    let local = NaiveDateTime::parse_from_str(value.trim(), "%d-%b-%Y %H:%M:%S")?;
    Ok(local
        .and_local_timezone(ist()?)
        .single()
        .ok_or("ambiguous publication time")?
        .to_utc())
}

fn attachment(url: &str) -> Result<Url, Error> {
    let url = Url::parse(url.trim())?;
    let filename = url
        .path()
        .strip_prefix("/corporate/xbrl/")
        .ok_or("invalid XBRL path")?;
    if !nse_https(&url)
        || !matches!(
            url.host_str(),
            Some("nsearchives.nseindia.in" | "nsearchives.nseindia.com" | "archives.nseindia.com")
        )
        || url.query().is_some()
        || url.fragment().is_some()
        || !filename.to_ascii_lowercase().ends_with(".xml")
        || !filename
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    {
        return Err("invalid NSE XBRL URL".into());
    }
    Ok(url)
}

pub(super) fn rss(body: &[u8]) -> Result<(u64, Vec<Entry>), Error> {
    let xml = roxmltree::Document::parse(std::str::from_utf8(body)?)?;
    let channel = xml
        .root_element()
        .children()
        .find(|node| node.has_tag_name("channel"))
        .ok_or("expected an NSE RSS channel")?;
    let ttl = channel
        .children()
        .find(|node| node.has_tag_name("ttl"))
        .and_then(|node| node.text())
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(5);
    let mut entries = Vec::new();
    for item in channel.children().filter(|node| node.has_tag_name("item")) {
        let field = |name| {
            item.children()
                .find(|node| node.has_tag_name(name))
                .and_then(|node| node.text())
                .ok_or("missing RSS field")
        };
        match field("link").and_then(|url| attachment(url).map_err(|_| "unsupported attachment")) {
            Ok(url) => entries.push(Entry {
                url,
                published: nse_time(field("pubDate")?)?,
                isin: None,
                symbol: None,
                legacy_html: None,
            }),
            Err(error) => eprintln!("Skipped an RSS entry: {error}"),
        }
    }
    Ok((ttl.saturating_mul(60).max(MIN_INTERVAL), entries))
}

pub(super) async fn legacy(
    client: &Client,
    args: &Args,
    symbol: &str,
) -> Result<Vec<Entry>, Error> {
    let start = args.start.ok_or("missing start date")?;
    let end = args.end.ok_or("missing end date")?;
    if start > end
        || symbol.is_empty()
        || !symbol
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || b"&-".contains(&byte))
    {
        return Err("invalid date range or NSE equity symbol".into());
    }
    let mut url = Url::parse(LEGACY)?;
    url.query_pairs_mut()
        .append_pair("index", "equities")
        .append_pair("period", "Quarterly")
        .append_pair("symbol", symbol)
        .append_pair("from_date", &start.format("%d-%m-%Y").to_string())
        .append_pair("to_date", &end.format("%d-%m-%Y").to_string());
    let body = fetch(client, url).await?;
    let records: Vec<LegacyResult> = serde_json::from_slice(&body)?;
    archive(
        &args
            .archive
            .join("metadata")
            .join(format!("{symbol}-{start}-{end}.json")),
        &body,
    )?;
    let mut entries = Vec::new();
    for row in records {
        let published = nse_time(&row.published)?;
        if row.symbol != symbol
            || !(start..=end).contains(&published.with_timezone(&ist()?).date_naive())
        {
            return Err("NSE returned a different symbol or date range".into());
        }
        let xbrl = row
            .xbrl
            .filter(|link| !matches!(link.trim(), "" | "-") && !link.ends_with("/-"));
        let (link, legacy_html) = if let Some(link) = xbrl {
            (attachment(&link)?, None)
        } else if let Some(link) = row
            .html
            .filter(|link| !matches!(link.trim(), "" | "-") && !link.ends_with("/-"))
        {
            let url = Url::parse(&link)?;
            let filename = url
                .path()
                .strip_prefix("/archives/financial_results/financial_res_")
                .ok_or("unexpected legacy filing path")?;
            if !nse_https(&url)
                || url.query().is_some()
                || url.fragment().is_some()
                || !filename.ends_with(".html")
                || !filename
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
            {
                return Err("unexpected NSE legacy HTML URL".into());
            }
            let parse =
                |value: Option<&str>| NaiveDate::parse_from_str(value.unwrap_or(""), "%d-%b-%Y");
            (
                url,
                Some(LegacyHtml {
                    start: parse(row.start.as_deref())?,
                    end: parse(row.end.as_deref())?,
                    scope: row.consolidated.ok_or("missing legacy result scope")?,
                }),
            )
        } else {
            eprintln!("{symbol} {published}: NSE did not publish a structured attachment");
            continue;
        };
        entries.push(Entry {
            url: link,
            published,
            isin: row.isin,
            symbol: Some(row.symbol),
            legacy_html,
        });
    }
    Ok(entries)
}
