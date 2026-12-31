use anyhow::{Context, Result};
use fedivers_server::{httpsig, keys};
use url::Url;

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let target = args.next().context("usage: fetch_signed URL PEM")?;
    let pem_path = args.next().context("usage: fetch_signed URL PEM")?;

    let pem = std::fs::read_to_string(&pem_path)
        .with_context(|| format!("lecture de {pem_path}"))?;
    let key = keys::transport_from_private_pem(&pem)?;
    let url = Url::parse(&target)?;

    let headers = httpsig::sign_get_request(
        &key,
        "https://fedivers.veloinfo.quebec/users/alice#main-key",
        &url,
        &httpsig::http_date_now(),
    )?;

    let response = reqwest::Client::new()
        .get(url)
        .headers(headers)
        .header("accept", "application/activity+json")
        .send()
        .await?;

    println!("status: {}", response.status());
    let body = response.text().await?;
    println!("body: {}", body.chars().take(800).collect::<String>());
    Ok(())
}
