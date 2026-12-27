"""Offline regression tests for archived reports and financial staging."""
import csv
import datetime as dt
import io
from pathlib import Path
import tempfile
import unittest
import zipfile

from nse_archive import validate
from nse_financials import facts, stage

SAMPLE = """<xbrl><Symbol>EXAMPLE</Symbol>
<NatureOfReportStandaloneConsolidated>Standalone</NatureOfReportStandaloneConsolidated>
<context id="q"><period><startDate>2024-01-01</startDate><endDate>2024-03-31</endDate></period></context>
<context id="y"><period><startDate>2024-01-01</startDate><endDate>2024-03-31</endDate></period></context>
<DateOfStartOfReportingPeriod contextRef="y">2023-04-01</DateOfStartOfReportingPeriod>
<DateOfEndOfReportingPeriod contextRef="y">2024-03-31</DateOfEndOfReportingPeriod>
<unit id="r"><measure>iso4217:INR</measure></unit>
<RevenueFromOperations unitRef="r" contextRef="q">200</RevenueFromOperations>
<RevenueFromOperations unitRef="r" contextRef="y">850</RevenueFromOperations></xbrl>"""


class Reports(unittest.TestCase):
    def test_legacy_reporting_period(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)/'report.xml'
            path.write_text(SAMPLE)
            _, data = facts(path)
            self.assertEqual([str(r[2]) for r in data], ['2024-01-01', '2023-04-01'])
            self.assertEqual([int(r[-1]) for r in data], [200, 850])

    def test_manifest_timestamp(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root)/'report.xml'
            path.write_text(SAMPLE)
            m = Path(root)/'manifest.csv'
            output = Path(root)/'stage'
            raw = 'file,symbol,isin,exchange,published_at\nreport.xml,EXAMPLE,INE000000001,NSE,'
            for timestamp in ('2024-03-30T10:30:00+05:30', '2024-04-16T12:00:00'):
                m.write_text(raw + timestamp)
                with self.assertRaises(ValueError):
                    stage(m,output)
            m.write_text(raw+'2024-04-16T12:00:00+05:30')
            stage(m,output)
            with next(output.glob('2024-04-16*.csv')).open() as f:
                self.assertEqual(len(list(csv.DictReader(f))),2)

    def test_empty_notice_is_a_gap(self):
        data = io.BytesIO()
        with zipfile.ZipFile(data,'w') as z:
            z.writestr('Bc100122.csv', '')
        with self.assertRaises(ValueError):
            validate(data.getvalue(),dt.date(2022,1,10),'actions')


if __name__ == '__main__':
    unittest.main()
