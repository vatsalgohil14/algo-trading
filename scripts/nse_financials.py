"""Normalize undimensioned Ind AS XBRL facts. Requires dissemination metadata for import."""
import argparse
import csv
import datetime as dt
import decimal
import hashlib
from pathlib import Path
import sys
import xml.etree.ElementTree as ET

FACTS = {
    'RevenueFromOperations', 'ProfitBeforeTax', 'ProfitLossForPeriod',
    'FinanceCosts', 'BorrowingsCurrent', 'BorrowingsNoncurrent', 'Equity',
    'Assets', 'CashFlowsFromUsedInOperatingActivities',
    'BasicEarningsLossPerShareFromContinuingAndDiscontinuedOperations',
    'BasicEarningsLossPerShareFromContinuingOperations',
}
HEADER = ['published_at', 'exchange', 'filing_id', 'isin', 'symbol', 'scope',
          'period_start', 'period_end', 'metric', 'unit', 'amount']
IST = dt.timezone(dt.timedelta(hours=5, minutes=30))


def local(node):
    return node.tag.split('}')[-1]


def facts(path):
    raw = path.read_bytes()
    if len(raw) > 20000000 or b'<!DOCTYPE' in raw.upper() or b'\0' in raw:
        raise ValueError('Unsupported XBRL document')
    root = ET.fromstring(raw)
    if local(root) != 'xbrl':
        raise ValueError('Expected an XBRL instance')
    def unique(name):
        values = {(x.text or '').strip() for x in root if local(x) == name}
        if len(values) != 1 or '' in values:
            raise ValueError(f'Absent or ambiguous {name}')
        return values.pop()

    symbol = unique('Symbol')
    scope = unique('NatureOfReportStandaloneConsolidated')
    periods = {}
    for ctx in root.findall('{*}context'):
        if any(local(x) in ('explicitMember','typedMember','scenario','segment') for x in ctx.iter()):
            continue
        period = ctx.find('{*}period')
        if period is None:
            raise ValueError('No context period')
        end = period.findtext('{*}instant') or period.findtext('{*}endDate')
        start = period.findtext('{*}startDate')
        end = dt.date.fromisoformat(end)
        start = dt.date.fromisoformat(start) if start else None
        if start and start > end:
            raise ValueError('Reversed reporting period')
        periods[ctx.attrib['id']] = (start, end)
    # Some legacy NSE filings give OneD and FourD the same XML dates.
    # Issuer reporting-period facts on each context distinguish quarter from YTD.
    for ref, (start, end) in periods.items():
        if start is None:
            continue
        labels = {local(x): x.text for x in root if x.get('contextRef') == ref
                  and local(x) in ('DateOfStartOfReportingPeriod','DateOfEndOfReportingPeriod')}
        if labels:
            actual_start = dt.date.fromisoformat(labels['DateOfStartOfReportingPeriod'])
            actual_end = dt.date.fromisoformat(labels['DateOfEndOfReportingPeriod'])
            if actual_start > actual_end or actual_end != end:
                raise ValueError('Inconsistent reporting period')
            periods[ref] = (actual_start, actual_end)
    units = {}
    for unit in root.findall('{*}unit'):
        measures = [x.text.split(':')[-1] for x in unit.iter() if local(x)=='measure' and x.text]
        units[unit.attrib['id']] = '/'.join(measures)
    found = {}
    for item in root:
        metric = local(item)
        ref = item.get('contextRef')
        if metric not in FACTS or ref not in periods or not item.text or not item.text.strip():
            continue
        unit = units[item.attrib['unitRef']]
        if unit != ('INR/shares' if 'PerShare' in metric else 'INR'):
            raise ValueError(f'Unexpected {metric} unit {unit}')
        amount = decimal.Decimal(item.text.strip())
        if not amount.is_finite():
            raise ValueError('Nonfinite financial value')
        key = (symbol, scope, *periods[ref], metric, unit)
        if found.setdefault(key,amount) != amount:
            raise ValueError(f'Conflicting fact {key}')
    if not found:
        raise ValueError('No recognized Ind AS facts')
    return hashlib.sha256(raw).hexdigest(), [(*k,v) for k,v in found.items()]


def stage(manifest, dest):
    """Validate the entire manifest before publishing normalized files."""
    output = {}
    with manifest.open(encoding='utf-8-sig', newline='') as stream:
        for rec in csv.DictReader(stream):
            when = dt.datetime.fromisoformat(rec['published_at'])
            if when.utcoffset() is None:
                raise ValueError('Use exchange dissemination timestamp with UTC offset')
            day = when.astimezone(IST).date()
            exchange, isin = rec['exchange'], rec['isin']
            path = (manifest.parent/rec['file']).resolve()
            if (not path.is_relative_to(manifest.parent.resolve()) or path.suffix.lower()!='.xml'
                    or exchange not in ('NSE','BSE') or not isin.startswith('IN') or len(isin)!=12):
                raise ValueError('Invalid manifest row')
            digest, rows = facts(path)
            for symbol, scope, start, end, metric, unit, value in rows:
                if symbol != rec['symbol'] or end > day:
                    raise ValueError('Symbol or publication date mismatch')
                output.setdefault((day,digest,exchange),[]).append(
                    [when.isoformat(),exchange,digest,isin,symbol,scope,start,end,metric,unit,value])
    dest.mkdir(exist_ok=True, parents=True)
    for (day,digest,exchange), rows in output.items():
        target = dest/f'{day}_{exchange}_{digest}.csv'
        tmp = target.with_suffix('.tmp')
        with tmp.open('w',newline='') as f:
            w = csv.writer(f)
            w.writerow(HEADER)
            w.writerows(rows)
        tmp.replace(target)


if __name__=='__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('--preview', type=Path)
    mode.add_argument('--manifest', type=Path)
    args = parser.parse_args()
    if args.preview:
        writer = csv.writer(sys.stdout)
        writer.writerow(HEADER[4:])
        writer.writerows(facts(args.preview)[1])
    else:
        stage(args.manifest,Path('data/nse/financials'))
