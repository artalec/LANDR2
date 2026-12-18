use anyhow::{ensure, Result};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tokio::{
    io::{self, AsyncReadExt, AsyncWriteExt, DuplexStream},
    net::TcpStream,
};
#[derive(Default)]
pub struct Desk {
    pub status: String,
    pub code: String,
    pub peer: String,
    pub request: Option<oneshot::Sender<Option<bool>>>,
    pub stop: Option<oneshot::Sender<()>>,
    pub preset: usize,
}
pub type Shared = Arc<Mutex<Desk>>;
// Each connection uses fresh ephemeral keys. Compare the handshake fingerprint out of band.
pub async fn open(mut tcp: TcpStream, client: bool) -> Result<(DuplexStream, String)> {
    let b = snow::Builder::new("Noise_NN_25519_ChaChaPoly_SHA256".parse()?);
    let mut h = if client {
        b.build_initiator()?
    } else {
        b.build_responder()?
    };
    let mut packet = [0; 128];
    let mut plain = [0; 128];
    for send in [client, !client] {
        if send {
            let n = h.write_message(&[], &mut packet)?;
            tcp.write_u16(n as u16).await?;
            tcp.write_all(&packet[..n]).await?;
        } else {
            let n = tcp.read_u16().await? as usize;
            ensure!(n <= 128);
            tcp.read_exact(&mut packet[..n]).await?;
            ensure!(h.read_message(&packet[..n], &mut plain)? == 0);
        }
    }
    let code = h.get_handshake_hash()[..5]
        .iter()
        .map(|n| format!("{n:02X}"))
        .collect::<String>();
    let key = Mutex::new(h.into_transport_mode()?);
    let (app, pipe) = io::duplex(131072);
    tokio::spawn(async move {
        let (mut r, mut w) = tcp.into_split();
        let (mut rx, mut tx) = io::split(pipe);
        let up = async {
            let mut data = vec![0; 60000];
            let mut out = vec![0; 65535];
            loop {
                let n = rx.read(&mut data).await?;
                if n == 0 {
                    return Ok::<(), anyhow::Error>(());
                }
                let len = key.lock().unwrap().write_message(&data[..n], &mut out)?;
                w.write_u16(len as u16).await?;
                w.write_all(&out[..len]).await?;
            }
        };
        let down = async {
            let mut data = vec![0; 65535];
            let mut out = vec![0; 65535];
            loop {
                let n = r.read_u16().await? as usize;
                ensure!(n > 16);
                r.read_exact(&mut data[..n]).await?;
                let len = key.lock().unwrap().read_message(&data[..n], &mut out)?;
                tx.write_all(&out[..len]).await?;
            }
            #[allow(unreachable_code)]
            Ok::<(), anyhow::Error>(())
        };
        tokio::select! {_=up=>{},_=down=>{}}
    });
    Ok((app, code))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn paired() -> Result<()> {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let a = TcpStream::connect(l.local_addr()?).await?;
        let b = l.accept().await?.0;
        let (x, y) = tokio::try_join!(open(a, true), open(b, false))?;
        assert_eq!(x.1, y.1);
        let (mut a, mut b) = (x.0, y.0);
        let data = vec![35; 120000];
        a.write_all(&data).await?;
        let mut buf = vec![0; data.len()];
        b.read_exact(&mut buf).await?;
        assert_eq!(buf, data);
        b.write_u8(42).await?;
        assert_eq!(a.read_u8().await?, 42);
        Ok(())
    }
}
