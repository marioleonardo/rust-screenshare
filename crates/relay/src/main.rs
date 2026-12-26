use relay::Config;
use std::str::FromStr;

/// Configurazione da variabili d'ambiente, comoda con Docker e systemd.
fn var<T: FromStr>(name: &str) -> Option<T> {
    let v = std::env::var(name).ok().filter(|v| !v.is_empty())?;
    match v.parse() {
        Ok(v) => Some(v),
        Err(_) => {
            eprintln!("{name}: valore non valido");
            std::process::exit(2);
        }
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let base = Config::default();
    let cfg = Config {
        publish_key: var("PUBLISH_KEY"),
        max_viewers: var("MAX_VIEWERS").unwrap_or(base.max_viewers),
        max_rooms: var("MAX_ROOMS").unwrap_or(base.max_rooms),
        upstream: var("UPSTREAM"),
        oidc: var::<String>("OIDC_ISSUER").map(|issuer| {
            let Some(client_id) = var::<String>("OIDC_CLIENT_ID") else {
                eprintln!("OIDC_ISSUER richiede OIDC_CLIENT_ID");
                std::process::exit(2);
            };
            if !relay::oidc::secure(&issuer) {
                eprintln!("OIDC_ISSUER deve essere https");
                std::process::exit(2);
            }
            let web_client_id = var("OIDC_WEB_CLIENT_ID").unwrap_or(client_id.clone());
            relay::oidc::Oidc {
                issuer,
                client_id,
                web_client_id,
                role: var("OIDC_ROLE"),
                role_claim: var("OIDC_ROLE_CLAIM"),
                team_claim: var("OIDC_TEAM_CLAIM"),
                scopes: var("OIDC_SCOPES"),
            }
        }),
        direct: var("DIRECT").unwrap_or(true),
        stun: var::<String>("STUN").iter().flat_map(|s| s.split(',')).map(|s| s.trim().into()).collect(),
        data: var("DATA"),
        amqp: var("AMQP_URL").map(relay::Secret),
        max_file: var::<u64>("MAX_FILE_MB").map_or(base.max_file, |m| m << 20),
        smtp: var::<String>("SMTP_URL").map(|url| {
            let (Some(from), Some(server)) = (var("SMTP_FROM"), var("PUBLIC_URL")) else {
                eprintln!("SMTP_URL richiede SMTP_FROM e PUBLIC_URL");
                std::process::exit(2);
            };
            relay::Smtp { url: relay::Secret(url), from, server }
        }),
        trust_proxy: var("TRUST_PROXY").unwrap_or(false),
        tls_cert: var("TLS_CERT"),
        tls_key: var("TLS_KEY"),
        ..base
    };
    if cfg.publish_key.is_none() && cfg.oidc.is_none() && cfg.upstream.is_none() {
        eprintln!("Attenzione: senza PUBLISH_KEY chiunque può trasmettere.");
    }
    let addr: String = var("LISTEN").unwrap_or("0.0.0.0:7878".into());
    let tls = cfg.tls_cert.is_some() && cfg.tls_key.is_some();
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!(
        "Relay in ascolto su {}{} ({} dati: {})",
        if tls { "https" } else { "http" },
        listener.local_addr()?,
        if tls { "TLS, stanza+PIN+chiave" } else { "HTTP, stanza+PIN+chiave" },
        cfg.data.as_deref().map(|p| p.display().to_string()).unwrap_or_else(|| "in memoria".into())
    );
    relay::serve(listener, cfg, stop()).await
}

async fn stop() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
