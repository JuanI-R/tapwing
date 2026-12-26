//! Connection to Discord: requests with answers, and events.
use super::frame;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::windows::named_pipe::ClientOptions,
    sync::{mpsc, oneshot},
    time::timeout,
};

type Reply = oneshot::Sender<Result<Value>>;
/// `None` once the connection is closed.
type Pending = Arc<Mutex<Option<HashMap<String, Reply>>>>;

pub struct Event {
    pub name: String,
    pub data: Value,
}

pub struct Client {
    out: mpsc::UnboundedSender<(u32, Value)>,
    pending: Pending,
    next: AtomicU64,
    /// Identifier of this PC's user.
    pub me: Option<String>,
}

const WAIT: Duration = Duration::from_secs(6);

impl Client {
    /// Finds Discord's pipe. The receiver ends when the connection drops.
    pub async fn connect(client_id: &str) -> Result<(Self, mpsc::UnboundedReceiver<Event>)> {
        for n in 0..10 {
            if let Ok(pipe) = ClientOptions::new().open(format!(r"\\.\pipe\discord-ipc-{n}")) {
                return Self::over(pipe, client_id).await;
            }
        }
        bail!("Discord is not running")
    }

    pub async fn over<S>(
        stream: S,
        client_id: &str,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Event>)>
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        let (mut rd, mut wr) = tokio::io::split(stream);
        frame::write(
            &mut wr,
            frame::HANDSHAKE,
            &json!({"v": 1, "client_id": client_id}),
        )
        .await?;
        let (op, hello) = timeout(WAIT, frame::read(&mut rd))
            .await
            .context("Discord did not answer")??;
        if op == frame::CLOSE || hello["evt"] != "READY" {
            bail!(
                "Discord rejected the connection: {}",
                hello["message"].as_str().unwrap_or("no details")
            );
        }

        let me = hello["data"]["user"]["id"].as_str().map(Into::into);
        let (out, mut out_rx) = mpsc::unbounded_channel::<(u32, Value)>();
        let (events, events_rx) = mpsc::unbounded_channel();
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));

        tokio::spawn(async move {
            while let Some((op, v)) = out_rx.recv().await {
                if frame::write(&mut wr, op, &v).await.is_err() {
                    break;
                }
            }
        });

        let (waiting, pong) = (pending.clone(), out.downgrade());
        tokio::spawn(async move {
            while let Ok((op, msg)) = frame::read(&mut rd).await {
                match op {
                    frame::PING => match pong.upgrade() {
                        Some(tx) => drop(tx.send((frame::PONG, msg))),
                        None => break,
                    },
                    frame::CLOSE => break,
                    _ => dispatch(msg, &waiting, &events),
                }
            }
            // Pending requests get "connection lost" when their channels are dropped.
            waiting.lock().unwrap().take();
        });

        Ok((
            Self {
                out,
                pending,
                next: AtomicU64::new(1),
                me,
            },
            events_rx,
        ))
    }

    pub async fn request(&self, cmd: &str, args: Value) -> Result<Value> {
        self.send(cmd, None, args, WAIT).await
    }

    pub async fn request_slow(&self, cmd: &str, args: Value, wait: Duration) -> Result<Value> {
        self.send(cmd, None, args, wait).await
    }

    pub async fn subscribe(&self, event: &str, args: Value) -> Result<Value> {
        self.send("SUBSCRIBE", Some(event), args, WAIT).await
    }

    pub async fn unsubscribe(&self, event: &str, args: Value) -> Result<Value> {
        self.send("UNSUBSCRIBE", Some(event), args, WAIT).await
    }

    /// For commands Discord runs but never answers (camera and screen).
    pub fn fire(&self, cmd: &str, args: Value) -> Result<()> {
        let nonce = self.nonce();
        self.out
            .send((
                frame::FRAME,
                json!({"cmd": cmd, "args": args, "nonce": nonce}),
            ))
            .map_err(|_| anyhow!("the connection to Discord was lost"))
    }

    fn nonce(&self) -> String {
        self.next.fetch_add(1, Ordering::Relaxed).to_string()
    }

    async fn send(
        &self,
        cmd: &str,
        evt: Option<&str>,
        args: Value,
        wait: Duration,
    ) -> Result<Value> {
        let nonce = self.nonce();
        let (tx, rx) = oneshot::channel();
        match self.pending.lock().unwrap().as_mut() {
            Some(p) => p.insert(nonce.clone(), tx),
            None => bail!("the connection to Discord was lost"),
        };
        let mut msg = json!({"cmd": cmd, "args": args, "nonce": nonce});
        if let Some(e) = evt {
            msg["evt"] = e.into();
        }
        let _ = self.out.send((frame::FRAME, msg));
        match timeout(wait, rx).await {
            Ok(r) => r.map_err(|_| anyhow!("the connection to Discord was lost"))?,
            Err(_) => {
                if let Some(p) = self.pending.lock().unwrap().as_mut() {
                    p.remove(&nonce);
                }
                bail!("Discord did not answer {cmd}")
            }
        }
    }
}

fn dispatch(mut msg: Value, pending: &Pending, events: &mpsc::UnboundedSender<Event>) {
    let data = msg["data"].take();
    if let Some(nonce) = msg["nonce"].as_str() {
        let reply = pending
            .lock()
            .unwrap()
            .as_mut()
            .and_then(|p| p.remove(nonce));
        if let Some(reply) = reply {
            let _ = reply.send(if msg["evt"] == "ERROR" {
                Err(anyhow!(
                    "{}",
                    data["message"].as_str().unwrap_or("Discord error")
                ))
            } else {
                Ok(data)
            });
        }
    } else if let Some(name) = msg["evt"].as_str() {
        let _ = events.send(Event {
            name: name.into(),
            data,
        });
    }
}
