"""Run beside india-monthly.csv with Python 3.9+."""
import csv, math, random, statistics as stats
from datetime import date
from collections import defaultdict

groups = defaultdict(list)
with open('india-monthly.csv') as f:
    for row in csv.DictReader(f):
        groups[row['model']].append(row)
assert len(groups)==19

def years(rows):
    return (date.fromisoformat(rows[-1]['exit'])-date.fromisoformat(rows[0]['entry'])).days/365.25

def cagr(rows, key='net'):
    return math.expm1(sum(math.log1p(float(r[key])) for r in rows)/years(rows))

def paired(rows,ref):
    rng=random.Random(113)
    n=len(rows)
    diff=[math.log1p(float(a['net']))-math.log1p(float(b['net'])) for a,b in zip(rows,ref)]
    blocks=[sum(diff[(i+j)%n] for j in range(6)) for i in range(n)]
    samp=[]
    for _ in range(5000):
        x=sum(rng.choices(blocks,k=n//6))
        i=rng.randrange(n)
        x+=sum(diff[(i+j)%n] for j in range(n%6))
        samp.append(x*100/years(rows))
    samp.sort()
    return [sum(diff)*100/years(rows),samp[125],samp[4874]]

with open('india-summary.csv','w') as f:
    out=csv.writer(f)
    out.writerow('model,cagr_pct,stress_pct,sharpe,max_dd_pct,turns_per_year,2011_17_pct,2018_21_pct,2022_end_pct,log_edge_pp,lower95,upper95,broken_incl_missing,missing_entry,peak,trough'.split(','))
    for key,rows in groups.items():
        n=key.rsplit('_',1)[1]
        ref=groups['momentum_low_vol_'+('30' if n=='10' else n)]
        assert len(rows)==190 and all((a['entry'],a['exit'])==(b['entry'],b['exit']) for a,b in zip(rows,ref))
        net=[float(r['net']) for r in rows]
        last=rows[-1]
        vals=[100*cagr(rows),100*cagr(rows,'stress'),stats.mean(net)/stats.stdev(net)*math.sqrt(len(rows)/years(rows)),100*float(last['drawdown']),sum(float(r['turnover']) for r in rows)/years(rows)]
        vals.extend(100*cagr([r for r in rows if a<=int(r['entry'][:4])<b]) for a,b in [(2011,2018),(2018,2022),(2022,2027)])
        vals.extend(paired(rows,ref))
        out.writerow([key,*[round(x,2) for x in vals],*[sum(int(r[k]) for r in rows) for k in ('broken','missing')],last['peak'],last['trough']])

with open('india-robustness.csv','w') as f:
    out=csv.writer(f)
    out.writerow('model,winning_36m_windows_vs_current30,total_windows,post_2021_wins_monthly,post_2021_months,break_stress_cagr_pct,log_edge_vs_current30_pp,lower95,upper95'.split(','))
    ref=groups['momentum_low_vol_30']
    for key,rows in groups.items():
        pairs=list(zip(rows,ref))
        rolling=[cagr(rows[i:i+36])>cagr(ref[i:i+36]) for i in range(len(rows)-35)]
        recent=[float(a['net'])>float(b['net']) for a,b in pairs if a['entry']>='2022']
        n=int(key.rsplit('_',1)[1])
        for r in rows:
            r['penalty']=float(r['net'])-0.5*(int(r['broken'])-int(r['missing']))/n
        out.writerow([key,sum(rolling),len(rolling),sum(recent),len(recent),round(cagr(rows,'penalty')*100,2),*[round(x,2) for x in paired(rows,ref)]])
