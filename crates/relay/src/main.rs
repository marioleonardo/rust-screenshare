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

/// `on` o `off`, ma anche `true` e `false`.
fn switch(name: &str) -> Option<bool> {
    match var::<String>(name)?.to_lowercase().as_str() {
        "on" | "true" | "yes" | "1" => Some(true),
        "off" | "false" | "no" | "0" => Some(false),
        _ => {
            eprintln!("{name}: on oppure off");
            std::process::exit(2);
        }
    }
}

/// Il token di Zitadel, diretto o da un file (i segreti di Docker).
fn token() -> Option<String> {
    var("ZITADEL_TOKEN").or_else(|| {
        let file: String = var("ZITADEL_TOKEN_FILE")?;
        match std::fs::read_to_string(&file) {
            Ok(t) => Some(t.trim().to_string()).filter(|t| !t.is_empty()),
            Err(e) => {
                eprintln!("ZITADEL_TOKEN_FILE: {e}");
                std::process::exit(2);
            }
        }
    })
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    if std::env::args().any(|a| a == "--version") {
        println!("{}", video::APP);
        return Ok(());
    }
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
                admin: var("OIDC_ADMIN_ROLE").unwrap_or("admin".into()),
                owner: var("OIDC_OWNER_ROLE").unwrap_or("owner".into()),
            }
        }),
        zitadel: token().map(|token| {
            let Some(project) = var("ZITADEL_PROJECT") else {
                eprintln!("ZITADEL_TOKEN richiede ZITADEL_PROJECT");
                std::process::exit(2);
            };
            relay::admin::Zitadel { token: relay::Secret(token), project }
        }),
        direct: switch("DIRECT").unwrap_or(true),
        stun: var::<String>("STUN").iter().flat_map(|s| s.split(',')).map(|s| s.trim().into()).collect(),
        data: var("DATA"),
        apps: var("APPS"),
        amqp: var("AMQP_URL").map(relay::Secret),
        max_file: var::<u64>("MAX_FILE_MB").map_or(base.max_file, |m| m << 20),
        history: var("HISTORY").unwrap_or_default(),
        days: var("HISTORY_DAYS").unwrap_or(base.days),
        encryption: var("ENCRYPTION").unwrap_or_default(),
        guests: switch("GUESTS").unwrap_or(false),
        federation: switch("FEDERATION").unwrap_or(false).then(|| {
            var("PUBLIC_URL").unwrap_or_else(|| {
                eprintln!("FEDERATION richiede PUBLIC_URL, l'indirizzo https di questo server");
                std::process::exit(2);
            })
        }),
        federation_private: switch("FEDERATION_PRIVATE").unwrap_or(false),
        s3: var::<String>("S3_ENDPOINT").map(|endpoint| {
            let (Some(bucket), Some(key), Some(secret)) =
                (var("S3_BUCKET"), var("S3_ACCESS_KEY"), var("S3_SECRET_KEY"))
            else {
                eprintln!("S3_ENDPOINT richiede S3_BUCKET, S3_ACCESS_KEY e S3_SECRET_KEY");
                std::process::exit(2);
            };
            let region = var("S3_REGION").unwrap_or("us-east-1".into());
            relay::S3 { endpoint, bucket, region, key: relay::Secret(key), secret: relay::Secret(secret) }
        }),
        smtp: var::<String>("SMTP_URL").map(|url| {
            let (Some(from), Some(server)) = (var("SMTP_FROM"), var("PUBLIC_URL")) else {
                eprintln!("SMTP_URL richiede SMTP_FROM e PUBLIC_URL");
                std::process::exit(2);
            };
            relay::Smtp { url: relay::Secret(url), from, server }
        }),
        trust_proxy: switch("TRUST_PROXY").unwrap_or(false),
        tls: match (var("TLS_CERT"), var("TLS_KEY")) {
            (Some(cert), Some(key)) => Some(relay::tls::Files { cert, key }),
            (None, None) => None,
            _ => {
                eprintln!("TLS_CERT e TLS_KEY vanno insieme");
                std::process::exit(2);
            }
        },
        ..base
    };
    if cfg.publish_key.is_none() && cfg.oidc.is_none() && cfg.upstream.is_none() {
        eprintln!("Attenzione: senza PUBLISH_KEY chiunque può trasmettere.");
    }
    let addr: String = var("LISTEN").unwrap_or("0.0.0.0:7878".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    let scheme = if cfg.tls.is_some() { "https" } else { "http" };
    println!("Relay {} in ascolto su {scheme}://{}", video::APP, listener.local_addr()?);
    if !cfg.direct {
        println!("Solo WebSocket: nessuna porta UDP, tutto passa dal server.");
    }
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
