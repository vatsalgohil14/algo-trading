"""Read BC notices and fill absent index reports from NSE's dated PR packages."""
import csv
import datetime as dt
import io
from pathlib import Path
import zipfile

from nse_archive import action_member


def index_fallback(root, path, day):
    # Keep the original zip and record provenance for every reconstructed CSV.
    target = root / 'indices' / f'ind_close_all_{day:%d%m%Y}.csv'
    if target.exists():
        return
    with zipfile.ZipFile(path) as z:
        names = {f"pd{day:%d%m%Y}.csv", f"pd{day:%d%m%y}.csv"}
        member = next((x for x in z.namelist() if x.lower() in names), None)
        if not member or z.getinfo(member).file_size > 20_000_000:
            return
        raw = z.read(member).decode('latin1')
    found = {}
    aliases = {'cnx nifty': 'Nifty 50', 'cnx 500': 'Nifty 500', 'nifty 50': 'Nifty 50',
               'nifty 500': 'Nifty 500', 'india vix': 'India VIX'}
    for row in csv.DictReader(io.StringIO(raw), skipinitialspace=True):
        name = aliases.get((row.get('SECURITY') or '').strip().lower())
        if row.get('MKT') == 'Y' and name:
            if name in found:
                raise ValueError(f'Duplicate index in {path}')
            found[name] = row['CLOSE_PRICE'].strip()
    if len(found) != 3:
        return
    tmp = target.with_suffix('.tmp')
    with tmp.open('w', newline='') as f:
        writer = csv.writer(f)
        writer.writerow(['Index Name','Index Date','Closing Index Value','Source'])
        for name, value in found.items():
            writer.writerow([name,day.strftime('%d-%m-%Y'),value,f'{path.name}/{member}'])
    tmp.replace(target)
    print(f'{day}: recovered index closes from {path.name}/{member}')


def prepare(root):
    output = root/'notices'
    output.mkdir(exist_ok=True)
    (root/'indices').mkdir(exist_ok=True)
    for path in sorted((root/'actions').glob('PR*.zip')):
        day = dt.datetime.strptime(path.stem[2:],'%d%m%y').date()
        index_fallback(root,path,day)
        target = output/f'{day}.csv'
        if target.exists() and target.stat().st_mtime_ns >= path.stat().st_mtime_ns:
            continue
        with zipfile.ZipFile(path) as z:
            data = action_member(z,day)
        try:
            text = data.decode('utf-8-sig')
        except UnicodeDecodeError:
            text = data.decode('latin1')
        tmp = target.with_suffix('.tmp')
        tmp.write_text(text, encoding='utf-8')
        tmp.replace(target)


if __name__ == '__main__':
    prepare(Path('data/nse'))
