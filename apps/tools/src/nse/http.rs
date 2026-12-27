//! HTTP transport for official NSE data.
use nse::Error;
use reqwest::{Client, StatusCode, Url, redirect};
use std::{fs, io, path::Path, time::Duration};
const MAX_RESPONSE: usize = 20_000_000;
pub fn nse_https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "www.nseindia.in"
                    | "www.nseindia.com"
                    | "nsearchives.nseindia.in"
                    | "nsearchives.nseindia.com"
                    | "archives.nseindia.com"
            )
        )
}

pub async fn fetch(client: &Client, url: Url) -> Result<Vec<u8>, Error> {
    if !nse_https(&url) {
        return Err("expected an official NSE HTTPS resource".into());
    }
    let mut response = client.get(url).send().await?;
    if matches!(
        response.status(),
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    ) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("NSE returned HTTP {}", response.status()),
        )
        .into());
    }
    response.error_for_status_ref()?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > MAX_RESPONSE {
            return Err("NSE response exceeded 20 MB".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub fn archive(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    fs::create_dir_all(path.parent().ok_or("missing archive parent")?)?;
    let scratch = path.with_extension("part");
    fs::write(&scratch, bytes)?;
    fs::rename(scratch, path)?;
    Ok(())
}

pub fn declined(error: &Error) -> bool {
    error
        .downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
}

pub fn make_client() -> Result<Client, Error> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 4 && nse_https(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()?)
}
