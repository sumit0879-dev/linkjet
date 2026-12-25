use crate::crypto::sha256_fingerprint;
use crate::net_utils::{configure_socket, NetworkHooks};
use anyhow::{anyhow, Context, Result};
use linkjet_protocol::constants::MAX_CONTROL_FRAME;
use linkjet_protocol::transfer::{decode_control_frame, encode_control_frame, ControlMsg};
use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use socket2::SockRef;
use std::fs::File;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};
use tokio_rustls::client::TlsStream as ClientTlsStream;
use tokio_rustls::TlsConnector;

pub async fn connect_tls(
    addr: SocketAddr,
    client_cfg: Arc<ClientConfig>,
    expected_fp: Option<[u8; 32]>,
    is_data: bool,
    hooks: &dyn NetworkHooks,
) -> Result<(ClientTlsStream<TcpStream>, [u8; 32])> {
    let socket = if addr.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    {
        let sock_ref = SockRef::from(&socket);
        configure_socket(&sock_ref, is_data, hooks)?;
    }
    let tcp = tokio::time::timeout(Duration::from_secs(12), socket.connect(addr))
        .await
        .map_err(|_| anyhow!("TCP connect timed out"))?
        .context("TCP connect")?;

    let connector = TlsConnector::from(client_cfg);
    let sni = ServerName::try_from("linkjet.local")
        .expect("valid DNS name")
        .to_owned();
    let tls = tokio::time::timeout(Duration::from_secs(12), connector.connect(sni, tcp))
        .await
        .map_err(|_| anyhow!("TLS handshake timed out"))?
        .context("TLS connect handshake")?;

    let certs = tls
        .get_ref()
        .1
        .peer_certificates()
        .ok_or_else(|| anyhow!("peer presented no certificate"))?;
    let first_cert = certs
        .first()
        .ok_or_else(|| anyhow!("peer presented empty certificate chain"))?;
    let peer_fp = sha256_fingerprint(first_cert.as_ref());
    if let Some(exp) = expected_fp {
        if peer_fp != exp {
            return Err(anyhow!("peer certificate fingerprint mismatch"));
        }
    }
    Ok((tls, peer_fp))
}

pub async fn write_control_msg<W: AsyncWrite + Unpin>(writer: &mut W, msg: &ControlMsg) -> Result<()> {
    let bytes = encode_control_frame(msg)?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_control_msg<R: AsyncRead + Unpin>(reader: &mut R) -> Result<ControlMsg> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_CONTROL_FRAME {
        return Err(anyhow!("control frame too large: {len}"));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(decode_control_frame(&payload)?)
}

/// Cancel-safe frame reader for `tokio::select!` loops owning a TLS stream directly.
pub struct ControlFrameReader {
    hdr: [u8; 4],
    hdr_pos: usize,
    payload: Vec<u8>,
    pay_pos: usize,
}

impl Default for ControlFrameReader {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlFrameReader {
    pub fn new() -> Self {
        Self {
            hdr: [0u8; 4],
            hdr_pos: 0,
            payload: Vec::new(),
            pay_pos: 0,
        }
    }

    pub async fn next_msg<R: AsyncRead + Unpin>(&mut self, reader: &mut R) -> Result<ControlMsg> {
        loop {
            if self.hdr_pos < 4 {
                let n = reader.read(&mut self.hdr[self.hdr_pos..]).await?;
                if n == 0 {
                    return Err(anyhow!("control stream EOF"));
                }
                self.hdr_pos += n;
                if self.hdr_pos == 4 {
                    let len = u32::from_be_bytes(self.hdr) as usize;
                    if len > MAX_CONTROL_FRAME {
                        return Err(anyhow!("control frame too large: {len}"));
                    }
                    self.payload = vec![0u8; len];
                    self.pay_pos = 0;
                    if len == 0 {
                        let msg = decode_control_frame(&[])?;
                        self.hdr_pos = 0;
                        return Ok(msg);
                    }
                }
            } else {
                let n = reader.read(&mut self.payload[self.pay_pos..]).await?;
                if n == 0 {
                    return Err(anyhow!("control stream EOF mid-frame"));
                }
                self.pay_pos += n;
                if self.pay_pos == self.payload.len() {
                    let msg = decode_control_frame(&self.payload)?;
                    self.hdr_pos = 0;
                    self.pay_pos = 0;
                    self.payload.clear();
                    return Ok(msg);
                }
            }
        }
    }
}

pub fn pread_exact(file: &File, offset: u64, buf: &mut [u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.read_exact_at(buf, offset)?;
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0usize;
        while done < buf.len() {
            let n = file.seek_read(&mut buf[done..], offset + done as u64)?;
            if n == 0 {
                return Err(anyhow!("unexpected EOF reading at offset {offset}"));
            }
            done += n;
        }
        Ok(())
    }
}

pub fn pwrite_all(file: &File, offset: u64, buf: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.write_all_at(buf, offset)?;
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0usize;
        while done < buf.len() {
            let n = file.seek_write(&buf[done..], offset + done as u64)?;
            if n == 0 {
                return Err(anyhow!("short write at offset {offset}"));
            }
            done += n;
        }
        Ok(())
    }
}
