use chrono::NaiveDate;
use csv::{ReaderBuilder, Trim, Writer};
use std::{collections::HashSet, io::Read};

type Error = Box<dyn std::error::Error>;

pub fn parse(input: impl Read) -> Result<Vec<u8>, Error> {
    let mut reader = ReaderBuilder::new().trim(Trim::All).from_reader(input);
    let headers = reader.headers()?;
    let index = |name: &str| {
        headers
            .iter()
            .position(|h| h == name)
            .ok_or_else(|| format!("missing column {name}"))
    };
    let symbol = index("SYMBOL")?;
    let series = index("SERIES")?;
    let date = index("DATE1")?;
    let volume = index("TTL_TRD_QNTY")?;
    let qty = index("DELIV_QTY")?;
    let pct = index("DELIV_PER")?;
    let mut seen = HashSet::new();
    let mut session = None;
    let mut out = Writer::from_writer(Vec::new());
    out.write_record([
        "trade_date",
        "ticker",
        "series",
        "traded_qty",
        "delivered_qty",
        "delivery_pct",
    ])?;
    for (i, record) in reader.records().enumerate() {
        let r = record?;
        let get = |j| r.get(j).ok_or("short record");
        let s = get(series)?;
        if !matches!(s, "EQ" | "BE") {
            continue;
        }
        let t = get(symbol)?;
        let d = NaiveDate::parse_from_str(get(date)?, "%d-%b-%Y")?;
        if session.replace(d).is_some_and(|old| old != d)
            || t.is_empty()
            || !seen.insert((t.to_owned(), s.to_owned()))
        {
            return Err(format!(
                "row {}: mixed dates, missing symbol or duplicate {t} {s}",
                i + 2
            )
            .into());
        }
        let v = get(volume)?.parse::<i64>()?;
        let (q, p) = match (get(qty)?, get(pct)?) {
            ("" | "-", "" | "-") => (None, None),
            (a, b) => (Some(a.parse::<i64>()?), Some(b.parse::<f64>()?)),
        };
        if v < 0
            || q.zip(p).is_some_and(|(a, b)| {
                v == 0
                    || a < 0
                    || a > v
                    || !(0.0..=100.).contains(&b)
                    || (100. * a as f64 / v as f64 - b).abs() > 0.010001
            })
        {
            return Err(format!("row {}: inconsistent delivery for {t}", i + 2).into());
        }
        out.serialize((d.to_string(), t, s, v, q, p))?;
    }
    if seen.is_empty() {
        return Err("no EQ or BE rows".into());
    }
    Ok(out.into_inner()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    const HEAD: &str = "SERIES, SYMBOL, DATE1, DELIV_PER, DELIV_QTY, TTL_TRD_QNTY\n";
    #[test]
    fn normalizes() -> Result<(), Error> {
        let data = format!(
            "{HEAD} EQ, A, 03-Jun-2024, 33.33, 1, 3\nBE,B,03-Jun-2024,-,-,7\nGS,C,03-Jun-2024,50,1,2\nEQ,D,03-Jun-2024,0,0,9"
        );
        assert_eq!(
            String::from_utf8(parse(data.as_bytes())?)?,
            "trade_date,ticker,series,traded_qty,delivered_qty,delivery_pct\n2024-06-03,A,EQ,3,1,33.33\n2024-06-03,B,BE,7,,\n2024-06-03,D,EQ,9,0,0.0\n"
        );
        Ok(())
    }
    #[test]
    fn rejects_bad_data() {
        for tail in [
            "EQ,A,03-Jun-2024,25,1,4",
            "EQ,B,04-Jun-2024,25,1,4",
            "BE,B,03-Jun-2024,25,5,4",
            "EQ,B,03-Jun-2024,99,1,4",
            "EQ,B,03-Jun-2024,NaN,1,4",
        ] {
            assert!(parse(format!("{HEAD}EQ,A,03-Jun-2024,25,1,4\n{tail}").as_bytes()).is_err());
        }
        assert!(parse("<html>error</html>".as_bytes()).is_err());
    }
}
