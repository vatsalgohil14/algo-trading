//! Validate archived NSE reports. Pass --write to load the local QuestDB.
use chrono::NaiveDate;
use clap::Parser;
use nse::Error;
use std::path::PathBuf;
use store::{Record, Store, StoreConfig};

#[derive(Debug, Parser)]
struct Args {
    #[arg(long, default_value = "2015-01-01")]
    start: NaiveDate,
    #[arg(long)]
    end: Option<NaiveDate>,
    #[arg(long, default_value = "data/nse")]
    root: PathBuf,
    #[arg(long)]
    write: bool,
}
fn main() -> Result<(), Error> {
    let args = Args::parse();
    let store = if args.write {
        Some(Store::start(StoreConfig {
            sender_id: "nse_archive".into(),
            ..StoreConfig::default()
        })?)
    } else {
        None
    };
    let mut errors = 0;
    for (kind, dir, prefix, ext, fmt) in [
        ("indices", "indices", "ind_close_all_", "csv", "%d%m%Y"),
        ("delivery", "delivery", "MTO_", "DAT", "%d%m%Y"),
        ("actions", "notices", "", "csv", "%Y-%m-%d"),
        ("sectors", "sectors", "", "csv", "%Y-%m-%d"),
        ("financials", "financials", "", "csv", "%Y-%m-%d"),
    ] {
        if !args.root.join(dir).exists() && matches!(kind, "sectors" | "financials") {
            continue;
        }
        let mut files = Vec::new();
        for file in args.root.join(dir).read_dir()? {
            let path = file?.path();
            if path.extension().and_then(|v| v.to_str()) != Some(ext) {
                continue;
            }
            let s = path
                .file_stem()
                .and_then(|v| v.to_str())
                .and_then(|v| v.strip_prefix(prefix))
                .ok_or("unexpected filename")?;
            let date_part = if kind == "financials" {
                s.split_once('_').ok_or("filing filename")?.0
            } else {
                s
            };
            let day = NaiveDate::parse_from_str(date_part, fmt)?;
            if day >= args.start && args.end.is_none_or(|d| day <= d) {
                files.push((day, path))
            }
        }
        files.sort();
        let mut count = 0;
        for (day, path) in files {
            match nse::report(kind, day, &std::fs::read(&path)?) {
                Ok(rows) => {
                    if kind == "indices" && rows.len() != 3 {
                        eprintln!("{}: {} indices", path.display(), rows.len());
                        errors += 1;
                    }
                    println!("{kind},{day},{}", rows.len());
                    count += rows.len();
                    if let Some(db) = &store {
                        for row in rows {
                            db.write(Record::Nse(day, row))?
                        }
                    }
                }
                Err(e) => {
                    eprintln!("{}: {e}", path.display());
                    errors += 1
                }
            }
        }
        eprintln!("{kind}: {count} rows");
    }
    if let Some(db) = store {
        db.flush()?;
        let stats = db.stats();
        db.shutdown()?;
        eprintln!("{stats:?}");
        if stats.queued != stats.flushed_rows
            || stats.rejected_invalid + stats.flush_errors + stats.server_errors > 0
        {
            return Err("QuestDB rejected rows".into());
        }
    }
    if errors > 0 {
        return Err(format!("{errors} incomplete files, see stderr").into());
    }
    Ok(())
}
