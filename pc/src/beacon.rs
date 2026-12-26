//! Answers when the tablet looks for the PC on the network.
use crate::settings::{hash, Store};
use std::{net::Ipv4Addr, net::SocketAddr, sync::Arc};
use tokio::net::UdpSocket;

/// The answer proves this PC knows each paired tablet without revealing
/// anything, so the tablet never hands its token to an impostor.
fn answer(question: &[u8], hashes: impl Iterator<Item = String>) -> Option<String> {
    let nonce = std::str::from_utf8(question)
        .ok()?
        .strip_prefix("tapwing? ")?;
    if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let proofs = hashes
        .take(16)
        .map(|h| format!(" {}", hash(&format!("{h}:{nonce}"))));
    Some(format!("tapwing!{}", String::from_iter(proofs)))
}

pub async fn run(host: &str, port: u16, store: Arc<Store>) {
    let Ok(s) = UdpSocket::bind((host, port)).await else {
        return;
    };
    let mut buf = [0; 64];
    loop {
        // On Windows, receiving fails if whoever asked is already gone: carry on.
        let Ok((n, from)) = s.recv_from(&mut buf).await else {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            continue;
        };
        if !at_home(&from) {
            continue;
        }
        // Latest pairings first, in case there are many.
        let hashes: Vec<String> = store
            .get()
            .devices
            .iter()
            .rev()
            .map(|d| d.hash.clone())
            .collect();
        if let Some(a) = answer(&buf[..n], hashes.into_iter()) {
            let _ = s.send_to(a.as_bytes(), from).await;
        }
    }
}

fn at_home(a: &SocketAddr) -> bool {
    matches!(a.ip(), std::net::IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() || ip == Ipv4Addr::LOCALHOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_only_valid_questions() {
        let n = "00112233445566778899aabbccddeeff";
        let h = hash("token");
        let r = answer(format!("tapwing? {n}").as_bytes(), [h.clone()].into_iter()).unwrap();
        assert_eq!(r, format!("tapwing! {}", hash(&format!("{h}:{n}"))));
        assert_eq!(
            answer(format!("tapwing? {n}").as_bytes(), std::iter::empty()).unwrap(),
            "tapwing!"
        );
        assert!(answer(b"tapwing? short", std::iter::empty()).is_none());
        assert!(answer(b"\xff\xfe", std::iter::empty()).is_none());
    }

    #[test]
    fn ignores_what_comes_from_outside() {
        assert!(at_home(&"192.168.0.4:5000".parse().unwrap()));
        assert!(!at_home(&"8.8.8.8:53".parse().unwrap()));
    }
}
