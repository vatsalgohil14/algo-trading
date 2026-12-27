use super::{Args, persist::persist, source::Entry};
use chrono::{DateTime, Utc};
use nse::{
    Error,
    financials::{legacy_html, xbrl},
};
use reqwest::{Client, Url};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    path::Path,
    time::Duration,
};
use tools::nse::http::{archive, declined, fetch};

async fn document(client: &Client, path: &Path, url: &Url) -> Result<(Vec<u8>, bool), Error> {
    if path.is_file() {
        return Ok((fs::read(path)?, true));
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let body = fetch(client, url.clone()).await?;
    Ok((body, false))
}

pub(super) async fn load(client: &Client, args: &Args, entries: Vec<Entry>) -> Result<(), Error> {
    let log = args.archive.join("imported.csv");
    let mut seen: HashSet<(String, DateTime<Utc>)> = if args.replay || !log.exists() {
        HashSet::new()
    } else {
        csv::ReaderBuilder::new()
            .has_headers(false)
            .from_path(&log)?
            .deserialize()
            .collect::<Result<_, _>>()?
    };
    let mut accepted = Vec::new();
    let mut rows = Vec::new();
    for entry in entries {
        let identity = (entry.url.to_string(), entry.published);
        if !seen.insert(identity.clone()) {
            continue;
        }
        let (dir, extension) = if entry.legacy_html.is_some() {
            ("html", "html")
        } else {
            ("xml", "xml")
        };
        let path = args.archive.join(dir).join(format!(
            "{}.{}",
            xbrl::digest(identity.0.as_bytes()),
            extension
        ));
        let (bytes, cached) = match document(client, &path, &entry.url).await {
            Ok(value) => value,
            Err(error) if declined(&error) => return Err(error),
            Err(error) => {
                eprintln!("{}: {error}", entry.url);
                continue;
            }
        };
        let parsed = if let Some(period) = entry.legacy_html {
            match (entry.isin.as_deref(), entry.symbol.as_deref()) {
                (Some(isin), Some(symbol)) => legacy_html::filing(
                    &bytes,
                    &legacy_html::Publication {
                        published: entry.published,
                        isin,
                        symbol,
                        scope: &period.scope,
                        start: period.start,
                        end: period.end,
                    },
                ),
                _ => Err("legacy filing has no NSE identity".into()),
            }
        } else {
            xbrl::filing(
                &bytes,
                entry.published,
                "NSE",
                entry.isin.as_deref(),
                entry.symbol.as_deref(),
            )
        };
        if !cached {
            if parsed.is_ok() {
                archive(&path, &bytes)?;
            } else {
                archive(
                    &args
                        .archive
                        .join("unvalidated")
                        .join(path.file_name().ok_or("missing filing filename")?),
                    &bytes,
                )?;
            }
        }
        match parsed {
            Ok(facts) => {
                accepted.push(identity);
                rows.extend(facts);
            }
            Err(error) => eprintln!("{}: {error}", entry.url),
        }
    }
    println!(
        "Validated {} NSE publications with {} facts",
        accepted.len(),
        rows.len()
    );
    persist(rows, args.write)?;
    if args.write && !accepted.is_empty() {
        let file = OpenOptions::new().create(true).append(true).open(log)?;
        let mut output = csv::WriterBuilder::new()
            .has_headers(false)
            .from_writer(file);
        for identity in accepted {
            output.serialize(identity)?;
        }
        output.flush()?;
        output.get_ref().sync_data()?;
    }
    Ok(())
}
