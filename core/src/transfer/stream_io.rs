use crate::crypto::sha256_fingerprint;
use crate::net_utils::{configure_socket, NetworkHooks};
use anyhow::{anyhow, Context, Result};
use linkjet_protocol::constants::MAX_CONTROL_FRAME;
use linkjet_protocol::transfer::{decode_control_frame, encode_control_frame, ControlMsg};
use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use socket2::{Domain, Protocol, Socket, Type};
use std::fs::File;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream as ClientTlsStream;
use tokio_rustls::TlsConnector;

pub async fn connect_tls(
    addr: SocketAddr,
    client_cfg: Arc<ClientConfig>,
    expected_fp: Option<[u8; 32]>,
    is_data: bool,
    hooks: &dyn NetworkHooks,
) -> Result<(ClientTlsStream<TcpStream>, [u8; 32])> {
    let domain = if addr.is_ipv4() {
        Domain::IPV4
    } else {
        Domain::IPV6
    };
    let sock = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    configure_socket(&sock, is_data, hooks)?;
    sock.set_nonblocking(true)?;

    let connect_res = sock.connect(&addr.into());
    match connect_res {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock
            || e.raw_os_error() == Some(115) // EINPROGRESS
            || e.raw_os_error() == Some(10035) // WSAEWOULDBLOCK
        => {}
        Err(e) => return Err(e.into()),
    }

    let std_stream: std::net::TcpStream = sock.into();
    let tcp = TcpStream::from_std(std_stream)?;
    tcp.writable().await?;
    if let Some(err) = tcp.take_error()? {
        return Err(err.into());
    }

    let connector = TlsConnector::from(client_cfg);
    let sni = ServerName::try_from("linkjet.local")
        .expect("valid DNS name")
        .to_owned();
    let tls = connector
        .connect(sni, tcp)
        .await
        .context("TLS connect handshake")?;

    let certs = tls
        .get_ref()
        .1
        .peer_certificates()
        .ok_or_else(|| anyhow!("peer presented no certificate"))?;
    let peer_fp = sha256_fingerprint(certs[0].as_ref());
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
