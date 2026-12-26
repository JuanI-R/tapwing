//! Pipe messages: code (u32 LE), length (u32 LE) and JSON.
use anyhow::{bail, Result};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const HANDSHAKE: u32 = 0;
pub const FRAME: u32 = 1;
pub const CLOSE: u32 = 2;
pub const PING: u32 = 3;
pub const PONG: u32 = 4;

/// Safety cap: no Discord answer comes close to this size.
const MAX_LEN: usize = 16 * 1024 * 1024;

pub async fn read<R: AsyncRead + Unpin>(r: &mut R) -> Result<(u32, Value)> {
    let op = r.read_u32_le().await?;
    let len = r.read_u32_le().await? as usize;
    if len > MAX_LEN {
        bail!("Discord message too large ({len} bytes)");
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).await?;
    Ok((op, serde_json::from_slice(&body)?))
}

pub async fn write<W: AsyncWrite + Unpin>(w: &mut W, op: u32, body: &Value) -> Result<()> {
    let body = serde_json::to_vec(body)?;
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend(op.to_le_bytes());
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    w.write_all(&out).await?;
    w.flush().await?;
    Ok(())
}
