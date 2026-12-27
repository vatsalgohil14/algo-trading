"""Reconcile a complete nse-import manifest with daily QuestDB counts."""
import argparse
from collections import Counter
import csv
import datetime as dt
import json
from pathlib import Path
import time
import urllib.parse
import urllib.request

TABLES = {
    'indices': 'nse_index_close',
    'delivery': 'nse_delivery',
    'actions': 'nse_action_notice',
    'sectors': 'nse_industry_snapshot',
    'financials': 'exchange_financial_fact',
}


def query(sql):
    url = 'http://127.0.0.1:9000/exec?' + urllib.parse.urlencode({'query': sql})
    with urllib.request.urlopen(url, timeout=60) as f:
        return json.load(f)['dataset']


def reconcile(path, start, end):
    expected = Counter()
    with path.open() as f:
        for name, date, count in csv.reader(f):
            if str(start) <= date <= str(end):
                expected[date, name] += int(count)
    if not expected:
        raise ValueError('empty import manifest')
    actual = Counter()
    for name, table in TABLES.items():
        for date, count in query(
                f"select to_str(dateadd('m',330,ts),'yyyy-MM-dd') d,count() n from {table}"):
            if str(start) <= date <= str(end):
                actual[date, name] += count
    return expected, actual


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('manifest', type=Path)
    parser.add_argument('--start', type=dt.date.fromisoformat, default=dt.date(2015,1,1))
    parser.add_argument('--end', type=dt.date.fromisoformat, default=dt.date.today())
    parser.add_argument('--out', type=Path, default=Path("data/nse/coverage.csv"))
    args = parser.parse_args()
    for _ in range(10):
        want, got = reconcile(args.manifest, args.start, args.end)
        if want == got:
            break
        time.sleep(1)
    else:
        raise SystemExit(f"Mismatch, missing {list((want-got).items())[:8]}, extra {list((got-want).items())[:8]}")
    dates = sorted({day for day, name in got if name in ('delivery', 'indices', 'actions')})
    with args.out.open('w', newline='') as f:
        writer = csv.writer(f)
        writer.writerow(['report_date','delivery_rows','index_closes','notice_rows','flag'])
        for day in dates:
            flags = []
            if not got[day,'delivery']:
                flags.append('missing delivery')
            if got[day,'indices'] != 3:
                flags.append('check indices')
            if not got[day,'actions']:
                flags.append('no notices')
            writer.writerow([day, got[day,'delivery'],got[day,'indices'],got[day,'actions'],
                             ' / '.join(flags)])
            if flags:
                print(day, flags)
    for name in TABLES:
        counts = {d:n for (d,k),n in got.items() if name == k}
        print(name, sum(counts.values()), len(counts), min(counts, default='-'), max(counts, default='-'))


if __name__ == '__main__':
    main()
