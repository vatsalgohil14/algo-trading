# NSE research data from 2015

Use the existing local QuestDB configured by `scripts/questdb.sh`. The importer has no broker dependency, places no orders and leaves both price tables unchanged. Run from the repository root with the workspace Rust toolchain.

## Updating a date range

```bash
scripts/questdb.sh start
scripts/nse_update.sh 2026-12-24 2026-12-24
```

With no dates the script uses 2015-01-01 through the present IST day. The download calendar comes from the local daily price CSV, including special sessions. After its last date the script probes weekdays, including holidays. For later weekend sessions supply an updated price calendar. Missing reports return nonzero even after valid files have loaded. Check the gap log against holidays and re-run for missing days. A 403 or 429 pauses further requests. Existing files are reused. Run only one updater at a time.

The industry snapshot is dated on retrieval, even when updating historical dates. It is only imported if the range includes that date. Historical delivery and index data stay under `data/nse/` alongside the original PR archives. The versioned code excludes this directory from Git.

## Reading the tables

- `nse_delivery` contains NSE MTO delivery quantities for reported EQ and BE records. Missing symbols are unknown. Do not infer zero delivery. The universe can include funds. Match by trade date, symbol and series before making any company-only universe assumptions.
- `nse_index_close` stores Nifty 50, Nifty 500 and India VIX closes. Nifty closes are price indices, so they omit dividend reinvestment. Historical CNX names map to their corresponding Nifty names.
- `nse_action_notice` contains the daily BC report from each NSE PR archive. A single action can appear in multiple reports and series. The key records the dated source line. Do not sum repeated notices, infer dividend amounts from free text, or apply adjustments to already adjusted prices.
- `nse_industry_snapshot` contains dated observations from the NSE Nifty Total Market constituent file. Exclude dummy identifiers and REITs for company research. Do not apply later classifications to earlier dates.
- `exchange_financial_fact` stores validated statement facts by actual publication timestamp. Compare only equivalent statement scopes, units and periods. Filings require separate source metadata as described below.

Report date columns use midnight IST stored in UTC. Daily reports are end-of-day observations. For backtesting, use them no earlier than the next trading session and allow for reporting delays. Do not treat a date label as a release timestamp.

```sql
SELECT to_str(dateadd('m',330,ts),'yyyy-MM-dd') AS session_day, close
FROM nse_index_close WHERE index_name='INDIA VIX' ORDER BY ts DESC LIMIT 5;

SELECT symbol, industry, isin FROM nse_industry_snapshot
WHERE series IN ('EQ','BE') AND isin LIKE 'INE%'
LATEST ON ts PARTITION BY isin;
```

## Filing workflow

The XML parser supports selected undimensioned Ind AS fields only. It keeps separate quarter, cumulative and instant periods. Bank, insurance, non-Ind AS and missing filing formats need a separate mapping. XML IDs, unit checks and explicit reporting periods matter. Dates inside the statement cannot establish public availability.

Create a UTF-8 manifest with headers `file,symbol,isin,exchange,published_at`. Give the path to the XML below the manifest directory, the exact exchange symbol and ISIN, NSE or BSE, and the verified dissemination timestamp in ISO 8601 with its UTC offset. Preserve the source file.

```bash
cargo run --release --locked -p tools --bin nse-results -- --manifest data/filings/manifest.csv
cargo run --release --locked -p tools --bin nse-results -- --manifest data/filings/manifest.csv --write
```

The first command previews extracted facts. Load only directories of verified data. The daily market-report audit uses the same start and end dates as its import. Review the coverage and gap files together, as the audit cannot identify a session absent from every source.

## Sources and limitations

Use [NSE reports](https://www.nseindia.com/all-reports), [NSE industry file](https://archives.nseindia.com/content/indices/ind_niftytotalmarket_list.csv) and [NSE financial results](https://www.nseindia.in/companies-listing/corporate-filings-financial-results). NSE directs results for March 2025 and later to Integrated Filing Financials. No automatic historical filing feed is assumed. Historical index membership and merged or delisted securities remain outside this collection. Survivorship bias remains possible.

## Checks and archive exceptions

The importer reconciles counts and total delivered quantity against each MTO header before selecting equity rows. On 12 October 2018 the header excludes an IBVENTURES X2 record for 191,918 delivered units. Only this precise non-equity discrepancy is allowed. The April 6, 10 and 11 index files in 2023 used month-first dates. Their Nifty 50 closes matched the separate PD reports.

If the index report is absent, the preparation script can recover the three closes from the same session's PD file inside the exchange PR package. The derived CSV identifies its member in a Source column. An initial 404 remains in the download log even when this fills the date. Prefer the final coverage audit for loaded data. The 2 January 2018 PR file contains 2019 data and the 10 January 2022 BC file is empty. Neither is a verified zero-event day.

Offline checks:

```bash
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

## Official NSE results feed

The [NSE RSS directory](https://www.nseindia.in/static/rss-feed) links directly to the Integrated Filing Financials feed. The collector saves the original feed and linked XBRL under `data/filings/nse`. The RSS publication time is interpreted in IST, and company identifiers come from the XBRL or the corresponding NSE legacy result record. Unsupported filings remain in the raw archive with an error in the collector output.

Run a single pass, or keep a watcher in the foreground, from the repository root.

```bash
cargo build --release --locked -p tools --bin nse-results
scripts/questdb.sh start
target/release/nse-results --write
target/release/nse-results --watch --write
```

The watcher honors the feed's refresh interval, waits at least two seconds between new documents, and stops on HTTP 403 or 429. Keep its terminal running to continue monitoring. The RSS feed contains recent entries.

To reproduce the January 2015 NSE pilot:

```bash
target/release/nse-results --legacy-symbol RELIANCE --start 2015-01-01 --end 2015-01-31 --write
```

Legacy NSE export records can link to older HTML statements. For supported nonbank, noncumulative quarterly reports the collector verifies the statement's symbol, scope and period against the NSE listing, converts scaled rupee values, and uses separate `Legacy*` metric names where definitions differ. Report formats without a validated mapping are reported in the collector output. Historical coverage beyond these requests requires publication metadata and original attachments.

```sql
SELECT symbol, scope, period_start, period_end, metric, unit, amount, ts
FROM exchange_financial_fact
WHERE metric IN ('RevenueFromOperations', 'ProfitLossForPeriod', 'LegacyIncomeFromOperationsNet')
ORDER BY ts DESC LIMIT 20;
```

## Plan a Nifty 500 backfill

```bash
cargo run --release --locked -p tools --bin nse-data -- plan --start 2020-01-01
cargo run --release --locked -p tools --bin nse-data -- plan --start 2022-01-01
```

The planner saves a dated [Nifty 500 constituent list](https://www.niftyindices.com/indices/equity/broad-based-indices/nifty-500) and matches ISINs against the [NSE equity listing file](https://archives.nseindia.com/content/equities/EQUITY_L.csv). It reports the number of completed calendar quarters ending on or after each known listing date. An unmatched listing date is counted over the full selected range. The estimate uses today's cohort and assumes calendar-aligned results. It cannot model historical membership, changes in ISIN, unusual accounting periods, or coverage gaps in an exchange archive.

A quarter is counted as already covered if QuestDB has at least one quarterly NSE revenue or profit fact for the same ISIN and period end. This is a planning signal. Verify reporting scope, available metrics, and the original dissemination timestamp before research. The planner downloads the reference lists and reads QuestDB. It makes no requests for historical filings.

NSE lists a paid [Corporate Data SFTP product](https://www.nseindia.in/static/market-data/corporate-data-subscription) for daily distribution. Confirm historical availability, file formats and usage rights with NSE Data & Analytics before scheduling a bulk transfer. The public RSS feed continues to supply recent filings.
