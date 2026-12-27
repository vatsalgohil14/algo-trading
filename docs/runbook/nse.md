# NSE research data from 2015

Use the existing local QuestDB configured by `scripts/questdb.sh`. The importer has no broker dependency, places no orders and leaves both price tables unchanged. Run from the repository root with Python 3.9+ and the workspace Rust toolchain.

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

Preview an XML instance without writing anything.

```bash
python3 scripts/nse_financials.py --preview data/filings/report.xml
```

For import use a UTF-8 manifest with headers `file,symbol,isin,exchange,published_at`. Give the path to the XML below the manifest directory, the exact exchange symbol and ISIN, NSE or BSE, and a verified dissemination timestamp in ISO 8601 with its UTC offset. Do not substitute the quarter end, board meeting or a filename timestamp. Preserve source XML. Input files outside the manifest tree are rejected.

```bash
python3 scripts/nse_financials.py --manifest data/filings/manifest.csv
cargo run --release --locked -p tools --bin nse-import -- --write > data/nse/manifest.csv
python3 scripts/nse_audit.py data/nse/manifest.csv
```

For a partial import, pass the same start and end to the audit. Compare the gap log as well. The row audit alone cannot detect sessions absent from every source.

## Sources and limitations

Use [NSE reports](https://www.nseindia.com/all-reports), [NSE industry file](https://archives.nseindia.com/content/indices/ind_niftytotalmarket_list.csv) and [NSE financial results](https://www.nseindia.in/companies-listing/corporate-filings-financial-results). NSE directs results for March 2025 and later to Integrated Filing Financials. No automatic historical filing feed is assumed. Historical index membership and merged or delisted securities remain outside this collection. Survivorship bias remains possible.

## Checks and archive exceptions

The importer reconciles counts and total delivered quantity against each MTO header before selecting equity rows. On 12 October 2018 the header excludes an IBVENTURES X2 record for 191,918 delivered units. Only this precise non-equity discrepancy is allowed. The April 6, 10 and 11 index files in 2023 used month-first dates. Their Nifty 50 closes matched the separate PD reports.

If the index report is absent, the preparation script can recover the three closes from the same session's PD file inside the exchange PR package. The derived CSV identifies its member in a Source column. An initial 404 remains in the download log even when this fills the date. Prefer the final coverage audit for loaded data. The 2 January 2018 PR file contains 2019 data and the 10 January 2022 BC file is empty. Neither is a verified zero-event day.

Offline checks:

```bash
cargo test --locked --workspace
python3 scripts/test_nse.py
cargo clippy --locked --workspace --all-targets -- -D warnings
```
