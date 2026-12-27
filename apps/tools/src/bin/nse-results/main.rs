//! Read and import original NSE quarterly statements.
mod collector;
mod manifest;
mod persist;
mod source;

use chrono::{FixedOffset, NaiveDate, Utc};
use clap::Parser;
use collector::load;
use manifest::local_filings;
use nse::Error;
use reqwest::Url;
use source::{FEED, MIN_INTERVAL, legacy, rss};
use std::{
    fs::{self, File},
    path::PathBuf,
    time::Duration,
};
use tools::nse::http::{archive, declined, fetch, make_client};

#[derive(Debug, Parser)]
#[command(about = "Read original filing metadata and XBRL from NSE")]
struct Args {
    /// Check the NSE RSS feed continuously.
    #[arg(long, conflicts_with_all = ["legacy_symbol", "manifest"])]
    watch: bool,
    /// Write validated facts to the existing local QuestDB.
    #[arg(long)]
    write: bool,
    /// Legacy quarterly results for one symbol and dissemination date window.
    #[arg(long, requires_all = ["start", "end"])]
    legacy_symbol: Option<String>,
    #[arg(long, requires = "legacy_symbol")]
    start: Option<NaiveDate>,
    #[arg(long, requires = "legacy_symbol")]
    end: Option<NaiveDate>,
    #[arg(long, default_value = "data/filings/nse")]
    archive: PathBuf,
    /// Replay the current result set even if the acknowledgement log has it.
    #[arg(long)]
    replay: bool,
    /// CSV mapping locally saved XBRL to verified exchange publication metadata.
    #[arg(long, conflicts_with = "legacy_symbol")]
    manifest: Option<PathBuf>,
}

fn ist() -> Result<FixedOffset, Error> {
    FixedOffset::east_opt(19_800).ok_or_else(|| "invalid IST offset".into())
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let args = Args::parse();
    if let Some(manifest) = &args.manifest {
        return local_filings(manifest, args.write);
    }
    fs::create_dir_all(&args.archive)?;
    let lock = File::create(args.archive.join("collector.lock"))?;
    lock.try_lock()?;
    let client = make_client()?;
    if let Some(symbol) = &args.legacy_symbol {
        return load(&client, &args, legacy(&client, &args, symbol).await?).await;
    }
    loop {
        let mut interval = MIN_INTERVAL;
        let result = async {
            let body = fetch(&client, Url::parse(FEED)?).await?;
            let (ttl, entries) = rss(&body)?;
            interval = ttl;
            let filename = Utc::now().format("%Y%m%dT%H%M%S%fZ.xml").to_string();
            archive(&args.archive.join("rss").join(filename), &body)?;
            load(&client, &args, entries).await
        }
        .await;
        match result {
            Err(error) if args.watch && !declined(&error) => eprintln!("{error}"),
            result if !args.watch => return result,
            result => result?,
        }
        tokio::time::sleep(Duration::from_secs(interval)).await;
    }
}
