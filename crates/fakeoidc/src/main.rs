#[tokio::main]
async fn main() {
    let port = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(9090);
    let f = fakeoidc::Fake::start(port).await;
    println!("Zitadel finto su {}", f.issuer);
    std::future::pending::<()>().await
}
