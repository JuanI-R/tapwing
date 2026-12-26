//! The user's permission to control their Discord.
use super::client::Client;
use crate::{secret::unprotect, settings::DiscordAccount};
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Deserialize, PartialEq)]
pub struct Credentials {
    #[serde(rename = "discordClientId")]
    pub client_id: String,
    #[serde(rename = "discordClientSecret")]
    pub client_secret: String,
    #[serde(rename = "discordRedirectUri")]
    pub redirect_uri: String,
}

/// Discord requires it to grant the permission, but it is never opened.
pub const REDIRECT: &str = "http://127.0.0.1:3301";

impl Credentials {
    /// The ones entered on the PC page.
    pub fn saved(a: &DiscordAccount) -> Option<Self> {
        Some(Self {
            client_id: a.client_id.clone(),
            client_secret: unprotect(a.secret.as_ref()?).ok()?,
            redirect_uri: REDIRECT.into(),
        })
    }
}

const SCOPES: &[&str] = &[
    "rpc",
    "rpc.voice.write",
    "rpc.screenshare.write",
    "rpc.video.write",
];

/// To know whether the camera and the screen are live.
const STREAM_SCOPES: &[&str] = &["rpc.screenshare.read", "rpc.video.read"];

/// With `ask` false, no window ever appears in Discord.
pub async fn login(c: &Client, cred: &Credentials, ask: bool, stream: bool) -> Result<()> {
    let code = match authorize(c, cred, "none", 15, stream).await {
        Err(_) if ask => authorize(c, cred, "consent", 120, stream).await?,
        r => r?,
    };
    let cred = cred.clone();
    let token = tokio::task::spawn_blocking(move || exchange(&cred, &code)).await??;
    c.request("AUTHENTICATE", json!({ "access_token": token }))
        .await?;
    Ok(())
}

async fn authorize(
    c: &Client,
    cred: &Credentials,
    prompt: &str,
    secs: u64,
    stream: bool,
) -> Result<String> {
    let extra = if stream { STREAM_SCOPES } else { &[] };
    let scopes = [SCOPES, extra].concat();
    let args = json!({"scopes": scopes, "client_id": cred.client_id, "prompt": prompt});
    let r = c
        .request_slow("AUTHORIZE", args, Duration::from_secs(secs))
        .await?;
    Ok(r["code"]
        .as_str()
        .context("Discord did not return the permission")?
        .into())
}

fn exchange(cred: &Credentials, code: &str) -> Result<String> {
    let agent = ureq::AgentBuilder::new()
        .tls_connector(Arc::new(native_tls::TlsConnector::new()?))
        .timeout(Duration::from_secs(10))
        .build();
    let r = agent
        .post("https://discord.com/api/v10/oauth2/token")
        .send_form(&[
            ("client_id", &cred.client_id),
            ("client_secret", &cred.client_secret),
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &cred.redirect_uri),
        ]);
    match r {
        Ok(r) => {
            let v: Value = r.into_json()?;
            Ok(v["access_token"]
                .as_str()
                .context("Discord did not return the token")?
                .into())
        }
        Err(ureq::Error::Status(code, _)) => {
            bail!("Discord rejected the credentials (HTTP {code})")
        }
        Err(e) => Err(e.into()),
    }
}
