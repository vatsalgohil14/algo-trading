use super::persist::persist;
use chrono::{DateTime, Utc};
use nse::{Error, financials::xbrl};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize)]
struct LocalFiling {
    file: PathBuf,
    symbol: String,
    isin: String,
    exchange: String,
    published_at: DateTime<Utc>,
}

pub(super) fn local_filings(path: &Path, write: bool) -> Result<(), Error> {
    let root = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let mut rows = Vec::new();
    for record in csv::Reader::from_path(path)?.deserialize::<LocalFiling>() {
        let item = record?;
        let file = root.join(item.file).canonicalize()?;
        if !file.starts_with(&root)
            || !file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("xml"))
        {
            return Err("expected an XML file inside the manifest directory".into());
        }
        if file.metadata()?.len() > 20_000_000 {
            return Err("oversized local filing".into());
        }
        rows.extend(xbrl::filing(
            &fs::read(file)?,
            item.published_at,
            &item.exchange,
            Some(&item.isin),
            Some(&item.symbol),
        )?);
    }
    if rows.is_empty() {
        return Err("empty filing manifest".into());
    }
    persist(rows, write)
}
