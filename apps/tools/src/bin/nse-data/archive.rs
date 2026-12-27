use super::today;
use chrono::{Datelike, Days, NaiveDate, Weekday};
use clap::ValueEnum;
use nse::{Error, Row};
use reqwest::{Client, Url};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Cursor, Read},
    path::Path,
    time::Duration,
};
use tools::nse::http::{archive, declined, fetch, make_client};
use zip::ZipArchive;

const BASE: &str = "https://archives.nseindia.com/";

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(super) enum Report {
    Actions,
    Delivery,
    Indices,
}

impl Report {
    fn key(self) -> &'static str {
        match self {
            Self::Actions => "actions",
            Self::Delivery => "delivery",
            Self::Indices => "indices",
        }
    }
    fn file(self, date: NaiveDate) -> String {
        match self {
            Self::Actions => format!("PR{}.zip", date.format("%d%m%y")),
            Self::Delivery => format!("MTO_{}.DAT", date.format("%d%m%Y")),
            Self::Indices => format!("ind_close_all_{}.csv", date.format("%d%m%Y")),
        }
    }
    fn url(self, date: NaiveDate) -> Result<Url, Error> {
        let dir = match self {
            Self::Actions => "archives/equities/bhavcopy/pr",
            Self::Delivery => "archives/equities/mto",
            Self::Indices => "content/indices",
        };
        Ok(Url::parse(&format!("{BASE}{dir}/{}", self.file(date)))?)
    }
}

pub(super) fn calendar(
    path: &Path,
    start: NaiveDate,
    end: NaiveDate,
    extend: bool,
) -> Result<BTreeSet<NaiveDate>, Error> {
    let mut days = BTreeSet::<NaiveDate>::new();
    let mut previous = String::new();
    let mut reader = csv::Reader::from_path(path)?;
    let mut record = csv::StringRecord::new();
    while reader.read_record(&mut record)? {
        let value = record.get(0).ok_or("calendar has no date column")?;
        if value != previous {
            days.insert(value.parse()?);
            value.clone_into(&mut previous);
        }
    }
    let mut current = *days.last().ok_or("empty trading calendar")?;
    if extend {
        while current < end {
            current = current
                .checked_add_days(Days::new(1))
                .ok_or("calendar date overflow")?;
            if !matches!(current.weekday(), Weekday::Sat | Weekday::Sun) {
                days.insert(current);
            }
        }
    }
    days.retain(|date| (start..=end).contains(date));
    Ok(days)
}

fn member<R: Read + io::Seek>(
    zip: &mut ZipArchive<R>,
    date: NaiveDate,
    prefix: &str,
    limit: usize,
) -> Result<Option<(String, Vec<u8>)>, Error> {
    let short = format!("{prefix}{}.csv", date.format("%d%m%y"));
    let full = format!("{prefix}{}.csv", date.format("%d%m%Y"));
    let Some(name) = zip
        .file_names()
        .find(|name| name.eq_ignore_ascii_case(&short) || name.eq_ignore_ascii_case(&full))
        .map(str::to_owned)
    else {
        return Ok(None);
    };
    let file = zip.by_name(&name)?;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("oversized NSE archive member".into());
    }
    Ok(Some((name, bytes)))
}

fn notice<R: Read + io::Seek>(zip: &mut ZipArchive<R>, date: NaiveDate) -> Result<Vec<u8>, Error> {
    let (_, bytes) = member(zip, date, "bc", 10_000_000)?.ok_or("missing dated action file")?;
    if !bytes.starts_with(b"SERIES,SYMBOL") {
        return Err("empty or invalid action file".into());
    }
    Ok(bytes)
}

pub(super) struct DownloadOptions<'a> {
    pub(super) dates: BTreeSet<NaiveDate>,
    pub(super) start: NaiveDate,
    pub(super) end: NaiveDate,
    pub(super) snapshot: bool,
    pub(super) reports: &'a [Report],
}

pub(super) async fn download(root: &Path, options: DownloadOptions<'_>) -> Result<bool, Error> {
    let DownloadOptions {
        dates,
        start,
        end,
        snapshot,
        reports,
    } = options;
    if dates.is_empty() && !snapshot {
        return Err("no sessions in date range".into());
    }
    fs::create_dir_all(root)?;
    let keys = reports.iter().map(|kind| kind.key()).collect::<Vec<_>>();
    let mut gaps =
        csv::Writer::from_path(root.join(format!("gaps-{start}-{end}-{}.csv", keys.join("-"))))?;
    gaps.write_record(["date", "report", "reason"])?;
    let client = make_client()?;
    let mut missing = 0;
    let mut checked = 0;
    for (date, report) in dates
        .into_iter()
        .rev()
        .flat_map(|date| reports.iter().map(move |report| (date, *report)))
    {
        let path = root.join(report.key()).join(report.file(date));
        if !path.is_file() {
            let result = async {
                let raw = fetch_report(&client, report.url(date)?).await?;
                match report {
                    Report::Actions => {
                        notice(&mut ZipArchive::new(Cursor::new(&raw))?, date)?;
                    }
                    _ => {
                        nse::report(report.key(), date, &raw)?;
                    }
                }
                archive(&path, &raw)
            }
            .await;
            if let Err(error) = result {
                if declined(&error) {
                    gaps.write_record([date.to_string(), report.key().into(), error.to_string()])?;
                    gaps.flush()?;
                    return Err(error);
                }
                gaps.write_record([date.to_string(), report.key().into(), error.to_string()])?;
                missing += 1;
            }
        }
        checked += 1;
        if checked % 200 == 0 {
            gaps.flush()?;
            println!("{checked} reports checked through {date}, {missing} gaps");
        }
    }
    if snapshot {
        let day = today();
        let path = root.join("sectors").join(format!("{day}.csv"));
        if !path.exists() {
            let source = Url::parse(&format!(
                "{BASE}content/indices/ind_niftytotalmarket_list.csv"
            ))?;
            let raw = fetch_report(&client, source).await?;
            nse::report("sectors", day, &raw)?;
            archive(&path, &raw)?;
        }
    }
    gaps.flush()?;
    println!("{checked} reports checked, {missing} gaps");
    Ok(missing == 0)
}

async fn fetch_report(client: &Client, url: Url) -> Result<Vec<u8>, Error> {
    tokio::time::sleep(Duration::from_millis(250)).await;
    for seconds in [1, 2] {
        match fetch(client, url.clone()).await {
            Ok(bytes) => return Ok(bytes),
            Err(error)
                if declined(&error)
                    || error
                        .downcast_ref::<reqwest::Error>()
                        .and_then(reqwest::Error::status)
                        .is_some_and(|status| status.is_client_error()) =>
            {
                return Err(error);
            }
            Err(_) => tokio::time::sleep(Duration::from_secs(seconds)).await,
        }
    }
    fetch(client, url).await
}

fn latin1(bytes: &[u8]) -> String {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .unwrap_or_else(|_| bytes.iter().copied().map(char::from).collect())
}

fn index_fallback(
    zip: &mut ZipArchive<File>,
    date: NaiveDate,
    zip_name: &str,
    target: &Path,
) -> Result<(), Error> {
    let Some((member, bytes)) = member(zip, date, "pd", 20_000_000)? else {
        return Ok(());
    };
    let text = latin1(&bytes);
    let mut reader = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes());
    let headers = reader.headers()?.clone();
    let column = |name| {
        headers
            .iter()
            .position(|value| value == name)
            .ok_or("missing PD column")
    };
    let market = column("MKT")?;
    let name = column("SECURITY")?;
    let close = column("CLOSE_PRICE")?;
    let mut found = BTreeMap::new();
    for record in reader.records() {
        let row = record?;
        if row.get(market) != Some("Y") {
            continue;
        }
        let label = match row.get(name).unwrap_or("").to_ascii_lowercase().as_str() {
            "cnx nifty" | "nifty 50" => "Nifty 50",
            "cnx 500" | "nifty 500" => "Nifty 500",
            "india vix" => "India VIX",
            _ => continue,
        };
        let value = row.get(close).ok_or("missing PD close")?.parse::<f64>()?;
        if !value.is_finite() || value <= 0. || found.insert(label, value).is_some() {
            return Err("invalid or repeated PD index close".into());
        }
    }
    if found.len() != 3 {
        return Ok(());
    }
    let date_string = date.format(nse::index_date_format(date)).to_string();
    let source = format!("{zip_name}/{member}");
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record(["Index Name", "Index Date", "Closing Index Value", "Source"])?;
    for (label, value) in found {
        writer.serialize((label, &date_string, value, &source))?;
    }
    let bytes = writer.into_inner()?;
    if nse::report("indices", date, &bytes)?
        .iter()
        .all(|row| matches!(row, Row::Index { .. }))
    {
        archive(target, &bytes)?;
        println!("{date}: recovered index closes from {source}");
    }
    Ok(())
}

pub(super) fn prepare(root: &Path) -> Result<(), Error> {
    for entry in root.join("actions").read_dir()? {
        let path = entry?.path();
        let Some(filename) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(stamp) = filename
            .strip_prefix("PR")
            .and_then(|name| name.strip_suffix(".zip"))
        else {
            continue;
        };
        let date = NaiveDate::parse_from_str(stamp, "%d%m%y")?;
        let target = root.join("notices").join(format!("{date}.csv"));
        let index = root.join("indices").join(Report::Indices.file(date));
        let extract =
            !target.exists() || target.metadata()?.modified()? < path.metadata()?.modified()?;
        if extract || !index.exists() {
            let mut zip = ZipArchive::new(File::open(&path)?)?;
            if !index.exists() {
                index_fallback(&mut zip, date, filename, &index)?;
            }
            if extract {
                let text = latin1(&notice(&mut zip, date)?);
                archive(&target, text.trim_start_matches('\u{feff}').as_bytes())?;
            }
        }
    }
    Ok(())
}
