-- QuestDB schema. Apply with: scripts/questdb.sh init
--
-- Rules for this file:
--   * Every statement must be idempotent (IF NOT EXISTS) and end with ';'.
--   * Never edit a released table definition; add an ALTER TABLE below it.
--   * Market data uses DOUBLE. All timestamps are UTC; a daily candle is
--     stamped at midnight IST (18:30 UTC the day before).
--   * DEDUP keys make re-loading the same data safe (no duplicate rows).
--   * crates/store/src/schema.rs lists the same columns; a unit test keeps
--     the two in sync.

-- 1-minute candles (Nifty 50, Dec 2021 on): kept from the intraday research;
-- nothing writes here now.
CREATE TABLE IF NOT EXISTS bars_1m (
  ts TIMESTAMP,
  segment SYMBOL,
  security_id INT,
  symbol SYMBOL CAPACITY 8192,
  open DOUBLE,
  high DOUBLE,
  low DOUBLE,
  close DOUBLE,
  volume LONG,
  oi LONG,
  source SYMBOL
) TIMESTAMP(ts) PARTITION BY DAY WAL
DEDUP UPSERT KEYS(ts, segment, security_id);

-- Daily candles for every NSE stock (source dhan_daily) and a few ETFs
-- (dhan_daily_fund), written by dhan-daily. One row per day and stock.
CREATE TABLE IF NOT EXISTS bars_daily (
  ts TIMESTAMP,
  segment SYMBOL,
  security_id INT,
  symbol SYMBOL CAPACITY 8192,
  open DOUBLE,
  high DOUBLE,
  low DOUBLE,
  close DOUBLE,
  volume LONG,
  oi LONG,
  source SYMBOL
) TIMESTAMP(ts) PARTITION BY YEAR WAL
DEDUP UPSERT KEYS(ts, segment, security_id);

-- NSE dated reports. ts is the report date at IST midnight, not the release time.
-- Use from the next trading session. Notices are snapshots, not adjustment factors.
CREATE TABLE IF NOT EXISTS nse_delivery (
  ts TIMESTAMP,
  symbol SYMBOL,
  series SYMBOL,
  traded_qty LONG,
  delivered_qty LONG,
  delivery_pct DOUBLE
) TIMESTAMP(ts) PARTITION BY YEAR WAL
DEDUP UPSERT KEYS(ts, symbol, series);

CREATE TABLE IF NOT EXISTS nse_index_close (
  ts TIMESTAMP,
  index_name SYMBOL,
  close DOUBLE
) TIMESTAMP(ts) PARTITION BY YEAR WAL
DEDUP UPSERT KEYS(ts, index_name);

CREATE TABLE IF NOT EXISTS nse_industry_snapshot (
  ts TIMESTAMP,
  isin SYMBOL,
  symbol SYMBOL,
  industry SYMBOL
) TIMESTAMP(ts) PARTITION BY YEAR WAL
DEDUP UPSERT KEYS(ts, isin);

CREATE TABLE IF NOT EXISTS nse_action_notice (
  ts TIMESTAMP,
  symbol SYMBOL,
  series SYMBOL,
  source_line INT,
  purpose VARCHAR,
  ex_date TIMESTAMP,
  record_date TIMESTAMP
) TIMESTAMP(ts) PARTITION BY YEAR WAL
DEDUP UPSERT KEYS(ts, source_line);

-- XBRL facts use actual dissemination time for ts. Preserve restatements by filing hash.
CREATE TABLE IF NOT EXISTS exchange_financial_fact (
  ts TIMESTAMP,
  exchange SYMBOL,
  filing_id VARCHAR,
  isin SYMBOL,
  symbol SYMBOL,
  scope SYMBOL,
  period_start TIMESTAMP,
  period_end TIMESTAMP,
  metric SYMBOL,
  unit SYMBOL,
  amount DOUBLE
) TIMESTAMP(ts) PARTITION BY YEAR WAL
DEDUP UPSERT KEYS(ts, exchange, filing_id, isin, scope, period_start, period_end, metric);

-- Retain original series so research can exclude REITs and other non-company rows.
ALTER TABLE nse_industry_snapshot ADD COLUMN IF NOT EXISTS series SYMBOL;
