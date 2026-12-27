//! Normalize one NSE Full Bhavcopy and Security Deliverable Data file.
//! cargo run -p tools --bin nse-delivery -- sec_bhavdata_full_03062024.csv > clean.csv
//! EQ and BE can include funds. Resolve dated security identities before stock research.
use nse::{Error, bhav::parse};
fn main() -> Result<(), Error> {
    use std::io::Write;
    let path = std::env::args_os()
        .nth(1)
        .ok_or("usage: nse-delivery FILE.csv")?;
    let data = parse(std::fs::File::open(path)?)?;
    std::io::stdout().lock().write_all(&data)?;
    Ok(())
}
