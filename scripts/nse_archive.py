"""Cache dated NSE reports. Run from the repository root, then use nse_prepare.py."""
import argparse
import concurrent.futures
import csv
import datetime as dt
import http.client
import io
from pathlib import Path
import threading
import time
import urllib.error
import urllib.request
import zipfile

ROOT = Path("data/nse")
URL = "https://archives.nseindia.com/"
REPORTS = {
    "actions": "archives/equities/bhavcopy/pr/PR%d%m%y.zip",
    "delivery": "archives/equities/mto/MTO_%d%m%Y.DAT",
    "indices": "content/indices/ind_close_all_%d%m%Y.csv",
    "sectors": "content/indices/ind_niftytotalmarket_list.csv",
}
DATED = ("actions", "delivery", "indices")
# Cross-checked against the Nifty 50 closes in the dated PR archives.
US_DATES = {"2023-04-06", "2023-04-10", "2023-04-11"}
IST = dt.timezone(dt.timedelta(hours=5, minutes=30))
stop = threading.Event()
lock = threading.Lock()
last = 0.0


def action_member(z, day):
    names = {f"bc{day:%d%m%Y}.csv", f"bc{day:%d%m%y}.csv"}
    member = next((x for x in z.namelist() if x.lower() in names), None)
    if not member or not 0 < z.getinfo(member).file_size <= 10_000_000:
        raise ValueError("missing or invalid-sized action file")
    data = z.read(member)
    if not data.startswith(b"SERIES,SYMBOL"):
        raise ValueError("unexpected action header")
    return data


def validate(raw, day, kind):
    if not raw or b"<html" in raw[:500].lower():
        raise ValueError("unexpected response")
    if kind == "actions":
        with zipfile.ZipFile(io.BytesIO(raw)) as z:
            action_member(z, day)
    elif kind == "sectors":
        if not raw.startswith(b"Company Name,Industry,Symbol,Series,ISIN Code"):
            raise ValueError("unexpected industry file")
    else:
        fmt = "%d%m%Y" if kind == "delivery" else "%d-%m-%Y"
        if kind == "indices" and day.isoformat() in US_DATES:
            fmt = "%m-%d-%Y"
        if day.strftime(fmt).encode() not in raw[:3000]:
            raise ValueError("wrong report date")


def fetch(item):
    global last
    day, kind = item
    path = day.strftime(REPORTS[kind])
    name = f"{day}.csv" if kind == "sectors" else Path(path).name
    dest = ROOT / kind / name
    if dest.exists():
        return None
    for attempt in range(3):
        with lock:
            if stop.is_set():
                return "paused"
            time.sleep(max(0, last + 0.15 - time.monotonic()))
            last = time.monotonic()
        try:
            with urllib.request.urlopen(URL + path, timeout=20) as response:
                raw = response.read()
            validate(raw, day, kind)
        except urllib.error.HTTPError as exc:
            if exc.code in (403, 429):
                stop.set()
            if exc.code < 500:
                return str(exc.code)
        except (ValueError, zipfile.BadZipFile) as exc:
            return str(exc)
        except (OSError, EOFError, http.client.HTTPException):
            pass
        else:
            tmp = dest.with_suffix(".tmp")
            tmp.write_bytes(raw)
            tmp.replace(dest)
            return None
        time.sleep(2**attempt)
    return "network error"


def calendar(path, start, end, extend):
    # Only parse the first column of the large daily export.
    with open(path, "rb") as f:
        dates = {line.split(b",", 1)[0].strip(b'"\r\n') for line in f}
    days = {dt.date.fromisoformat(s.decode()) for s in dates if s.startswith(b"20")}
    if not days:
        raise ValueError("no dates in calendar")
    if extend:
        latest = max(days)
        for i in range(1, (end - latest).days + 1):
            day = latest + dt.timedelta(days=i)
            if day.weekday() < 5:
                days.add(day)
    return sorted((d for d in days if start <= d <= end), reverse=True)


def main():
    today = dt.datetime.now(IST).date()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--start", type=dt.date.fromisoformat, default=dt.date(2015, 1, 1))
    parser.add_argument("--end", type=dt.date.fromisoformat, default=today)
    parser.add_argument("--calendar", default="data/daily_nse_2008.csv")
    parser.add_argument("--reports", nargs="+", choices=DATED, default=DATED)
    parser.add_argument("--extend", action="store_true",
                        help="probe weekdays after the local calendar ends, including holidays")
    parser.add_argument("--snapshot", action="store_true",
                        help="also save current industries under today's IST date")
    args = parser.parse_args()
    days = calendar(args.calendar, args.start, args.end, args.extend)
    for k in REPORTS:
        (ROOT/k).mkdir(parents=True, exist_ok=True)
    jobs = [(day, k) for day in days for k in dict.fromkeys(args.reports)]
    if args.snapshot:
        jobs.append((today, "sectors"))
    if not jobs:
        raise SystemExit("no dates in range")
    failures = 0
    gaps = ROOT / f"gaps-{args.start}-{args.end}-{'-'.join(args.reports)}.csv"
    with concurrent.futures.ThreadPoolExecutor(4) as pool, gaps.open("w", newline="") as log:
        writer = csv.writer(log)
        writer.writerow(("date", "report", "reason"))
        for i, ((day, k), err) in enumerate(zip(jobs, pool.map(fetch, jobs)), 1):
            if err:
                failures += 1
                writer.writerow((day, k, err))
                log.flush()
            if i % 200 == 0 or i == len(jobs):
                print(i, len(jobs), day, failures, flush=True)
    return int(bool(failures))


if __name__ == "__main__":
    raise SystemExit(main())
