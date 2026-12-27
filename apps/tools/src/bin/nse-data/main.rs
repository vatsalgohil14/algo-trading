//! Download, prepare and audit NSE daily reports.
mod archive;
mod audit;
mod plan;

use archive::{DownloadOptions, Report, calendar, download, prepare};
use audit::audit;
use chrono::{NaiveDate, Utc};
use clap::{Parser, Subcommand};
use nse::Error;
use std::path::PathBuf;

#[derive(Debug, Parser)]
struct Args {
    #[arg(long, default_value = "data/nse", global = true)]
    root: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Fetch missing NSE archive reports for dates in the local trading calendar.
    Download {
        #[arg(long, default_value = "2015-01-01")]
        start: NaiveDate,
        #[arg(long)]
        end: Option<NaiveDate>,
        #[arg(long, default_value = "data/daily_nse_2008.csv")]
        calendar: PathBuf,
        /// Probe weekdays after the calendar ends.
        #[arg(long)]
        extend: bool,
        /// Save the latest industry classification snapshot.
        #[arg(long)]
        snapshot: bool,
        #[arg(
            long,
            value_enum,
            value_delimiter = ',',
            default_value = "actions,delivery,indices"
        )]
        reports: Vec<Report>,
    },
    /// Estimate quarterly filing coverage for the current Nifty 500 cohort.
    Plan {
        #[arg(long, default_value = "2020-01-01")]
        start: NaiveDate,
        #[arg(long)]
        through: Option<NaiveDate>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Extract and validate dated notices and missing price-index closes.
    Prepare,
    /// Compare each day's table counts against its import manifest.
    Audit {
        manifest: PathBuf,
        #[arg(long, default_value = "2015-01-01")]
        start: NaiveDate,
        #[arg(long)]
        end: Option<NaiveDate>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn today() -> NaiveDate {
    (Utc::now() + chrono::TimeDelta::minutes(330)).date_naive()
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let args = Args::parse();
    match args.command {
        Command::Download {
            start,
            end,
            calendar: path,
            extend,
            snapshot,
            reports,
        } => {
            let end = end.unwrap_or_else(today);
            let options = DownloadOptions {
                dates: calendar(&path, start, end, extend)?,
                start,
                end,
                snapshot,
                reports: &reports,
            };
            if !download(&args.root, options).await? {
                std::process::exit(3);
            }
        }
        Command::Plan {
            start,
            through,
            out,
        } => {
            plan::plan(
                &args.root,
                start,
                through.unwrap_or_else(today),
                out.as_deref(),
            )
            .await?
        }
        Command::Prepare => prepare(&args.root)?,
        Command::Audit {
            manifest,
            start,
            end,
            out,
        } => {
            audit(
                &manifest,
                &out.unwrap_or_else(|| args.root.join("coverage.csv")),
                start,
                end.unwrap_or_else(today),
            )
            .await?
        }
    }
    Ok(())
}
