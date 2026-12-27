use super::ist;
use nse::{Error, Row};
use store::{Record, Store, StoreConfig};

pub(super) fn persist(rows: Vec<Row>, write: bool) -> Result<(), Error> {
    if !write || rows.is_empty() {
        for row in &rows {
            if let Row::Financial {
                symbol,
                scope,
                end,
                metric,
                unit,
                amount,
                ..
            } = row
            {
                println!("{symbol},{scope},{end},{metric},{unit},{amount}");
            }
        }
        return Ok(());
    }
    let store = Store::start(StoreConfig {
        sender_id: "nse_results".into(),
        ..StoreConfig::default()
    })?;
    for row in rows {
        let Row::Financial { published, .. } = row else {
            return Err("expected financial fact".into());
        };
        store.write(Record::Nse(
            published.with_timezone(&ist()?).date_naive(),
            row,
        ))?;
    }
    store.flush()?;
    let stats = store.stats();
    store.shutdown()?;
    if stats.queued != stats.flushed_rows
        || stats.rejected_invalid + stats.flush_errors + stats.server_errors > 0
    {
        return Err("QuestDB rejected financial facts".into());
    }
    println!("QuestDB acknowledged {} facts", stats.flushed_rows);
    Ok(())
}
