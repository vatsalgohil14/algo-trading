//! One struct per table in `deploy/questdb/schema.sql`. Field names and
//! types mirror the columns exactly; keep the two in sync.

use std::sync::Arc;

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use nse::Row;
use questdb::ingress::{Buffer, TimestampMicros};

/// Shared text for symbol-like fields.
pub type Text = Arc<str>;

fn micros(ts: &DateTime<Utc>) -> TimestampMicros {
    TimestampMicros::new(ts.timestamp_micros())
}

type QResult = questdb::Result<()>;

/// A 1-minute or daily candle.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    /// Candle start.
    pub ts: DateTime<Utc>,
    pub segment: Text,
    pub security_id: i32,
    pub symbol: Text,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: i64,
    pub oi: Option<i64>,
    /// Where it came from, e.g. `dhan_hist`, `live`.
    pub source: Text,
}

impl Bar {
    fn append(&self, buf: &mut Buffer, table: &str) -> QResult {
        buf.table(table)?
            .symbol("segment", &*self.segment)?
            .symbol("symbol", &*self.symbol)?
            .symbol("source", &*self.source)?
            .column_i32("security_id", self.security_id)?
            .column_f64("open", self.open)?
            .column_f64("high", self.high)?
            .column_f64("low", self.low)?
            .column_f64("close", self.close)?
            .column_i64("volume", self.volume)?
            .column_i64_opt("oi", self.oi)?
            .at(micros(&self.ts))
    }
}

fn midnight_ist(day: NaiveDate) -> TimestampMicros {
    micros(&(day.and_time(chrono::NaiveTime::MIN).and_utc() - TimeDelta::minutes(330)))
}

/// Any row the store can write.
#[derive(Debug, Clone, PartialEq)]
pub enum Record {
    Bar1m(Bar),
    BarDaily(Bar),
    Nse(NaiveDate, Row),
}

impl Record {
    pub fn table(&self) -> &'static str {
        match self {
            Record::Nse(_, r) => match r {
                Row::Financial { .. } => "exchange_financial_fact",
                Row::Delivery { .. } => "nse_delivery",
                Row::Index { .. } => "nse_index_close",
                Row::Sector { .. } => "nse_industry_snapshot",
                Row::Action { .. } => "nse_action_notice",
            },
            Record::Bar1m(_) => "bars_1m",
            Record::BarDaily(_) => "bars_daily",
        }
    }

    /// Appends this row to a QWP buffer.
    pub fn append_to(&self, buf: &mut Buffer) -> questdb::Result<()> {
        match self {
            Record::Nse(day, row) => {
                let b = buf.table(self.table())?;
                match row {
                    Row::Financial {
                        published,
                        exchange,
                        filing_id,
                        isin,
                        symbol,
                        scope,
                        start,
                        end,
                        metric,
                        unit,
                        amount,
                    } => {
                        return b
                            .symbol("exchange", exchange.as_str())?
                            .symbol("isin", isin.as_str())?
                            .symbol("symbol", symbol.as_str())?
                            .symbol("scope", scope.as_str())?
                            .symbol("metric", metric.as_str())?
                            .symbol("unit", unit.as_str())?
                            .column_str("filing_id", filing_id.as_str())?
                            .column_ts_opt("period_start", start.map(midnight_ist))?
                            .column_ts("period_end", midnight_ist(*end))?
                            .column_f64("amount", *amount)?
                            .at(micros(published));
                    }
                    Row::Delivery {
                        symbol,
                        series,
                        traded,
                        delivered,
                        pct,
                    } => b
                        .symbol("symbol", symbol.as_str())?
                        .symbol("series", series.as_str())?
                        .column_i64("traded_qty", *traded)?
                        .column_i64("delivered_qty", *delivered)?
                        .column_f64("delivery_pct", *pct)?,
                    Row::Index { name, close } => b
                        .symbol("index_name", name.as_str())?
                        .column_f64("close", *close)?,
                    Row::Sector {
                        series,
                        symbol,
                        isin,
                        industry,
                    } => b
                        .symbol("isin", isin.as_str())?
                        .symbol("symbol", symbol.as_str())?
                        .symbol("industry", industry.as_str())?
                        .symbol("series", series.as_str())?,
                    Row::Action {
                        symbol,
                        series,
                        purpose,
                        ex,
                        record,
                        line,
                    } => b
                        .symbol("symbol", symbol.as_str())?
                        .symbol("series", series.as_str())?
                        .column_i32("source_line", *line)?
                        .column_str("purpose", purpose.as_str())?
                        .column_ts_opt("ex_date", ex.map(midnight_ist))?
                        .column_ts_opt("record_date", record.map(midnight_ist))?,
                }
                .at(midnight_ist(*day))
            }
            Record::Bar1m(b) | Record::BarDaily(b) => b.append(buf, self.table()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_encode_without_a_server() {
        let bar = Bar {
            ts: DateTime::from_timestamp(1_762_140_600, 0).unwrap(),
            segment: "NSE_EQ".into(),
            security_id: 2885,
            symbol: "RELIANCE".into(),
            open: 1.0,
            high: 2.0,
            low: 0.5,
            close: 1.5,
            volume: 10,
            oi: None,
            source: "test".into(),
        };
        let mut buf = Buffer::new_qwp_ws();
        let rows = [Record::Bar1m(bar.clone()), Record::BarDaily(bar)];
        for r in &rows {
            r.append_to(&mut buf).unwrap();
        }
        assert_eq!(buf.row_count(), 2);
        assert_eq!(rows[1].table(), "bars_daily");
    }
}
