use anyhow::{anyhow, Context, Result};
use hmac::{Hmac, Mac};
use linkjet_protocol::constants::{PAIR_LOCKOUT_SECS, PAIR_MAX_ATTEMPTS};
use rand::Rng;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName, Error as TlsError, ServerConfig,
    SignatureScheme,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

static CRYPTO_INIT: Once = Once::new();

#[allow(deprecated)]
pub fn ensure_crypto_provider() {
    CRYPTO_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

#[derive(Debug, Clone)]
pub struct DeviceIdentity {
    pub cert_der: Vec<u8>,
    pub key_der: Vec<u8>,
    pub fingerprint: [u8; 32],
}

impl DeviceIdentity {
    pub fn load_or_create(base_dir: &Path) -> Result<Self> {
        fs::create_dir_all(base_dir)?;
        let cert_path = base_dir.join("identity.cert.der");
        let key_path = base_dir.join("identity.key.der");

        if cert_path.exists() && key_path.exists() {
            let cert_der = fs::read(&cert_path).context("read identity cert")?;
            let key_der = fs::read(&key_path).context("read identity key")?;
            let fingerprint = sha256_fingerprint(&cert_der);
            return Ok(Self {
                cert_der,
                key_der,
                fingerprint,
            });
        }

        let ck = rcgen::generate_simple_self_signed(vec!["linkjet.local".to_string()])
            .context("generate self-signed cert")?;
        let cert_der = ck.cert.der().to_vec();
        let key_der = ck.key_pair.serialize_der();
        let fingerprint = sha256_fingerprint(&cert_der);

        let cert_tmp = base_dir.join("identity.cert.der.tmp");
        let key_tmp = base_dir.join("identity.key.der.tmp");
        fs::write(&cert_tmp, &cert_der)?;
        fs::write(&key_tmp, &key_der)?;
        fs::rename(&cert_tmp, &cert_path)?;
        fs::rename(&key_tmp, &key_path)?;

        Ok(Self {
            cert_der,
            key_der,
            fingerprint,
        })
    }
}

pub fn sha256_fingerprint(cert_der: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(cert_der);
    hasher.finalize().into()
}

pub fn generate_pin() -> String {
    let n: u32 = rand::thread_rng().gen_range(0..10_000);
    format!("{n:04}")
}

pub fn compute_pin_proof(
    pin: &str,
    nonce_a: &[u8; 16],
    nonce_b: &[u8; 16],
    initiator_fp: &[u8; 32],
    receiver_fp: &[u8; 32],
) -> [u8; 32] {
    let mut key_material = Vec::with_capacity(pin.len() + 32);
    key_material.extend_from_slice(pin.as_bytes());
    key_material.extend_from_slice(nonce_a);
    key_material.extend_from_slice(nonce_b);

    let mut mac = <HmacSha256 as Mac>::new_from_slice(&key_material)
        .expect("HMAC accepts keys of any length");
    mac.update(initiator_fp);
    mac.update(receiver_fp);
    mac.finalize().into_bytes().into()
}

pub struct PairingResponder {
    pin: String,
    nonce_a: [u8; 16],
    nonce_b: [u8; 16],
    initiator_fp: [u8; 32],
    receiver_fp: [u8; 32],
    failed_attempts: u8,
    locked_until: Option<Instant>,
}

impl PairingResponder {
    pub fn new(
        pin: String,
        nonce_a: [u8; 16],
        nonce_b: [u8; 16],
        initiator_fp: [u8; 32],
        receiver_fp: [u8; 32],
    ) -> Self {
        Self {
            pin,
            nonce_a,
            nonce_b,
            initiator_fp,
            receiver_fp,
            failed_attempts: 0,
            locked_until: None,
        }
    }

    pub fn verify(&mut self, proof: &[u8; 32]) -> Result<bool> {
        if let Some(until) = self.locked_until {
            if Instant::now() < until {
                return Err(anyhow!("pairing locked after too many failed attempts"));
            }
            self.locked_until = None;
            self.failed_attempts = 0;
        }

        let mut key_material = Vec::with_capacity(self.pin.len() + 32);
        key_material.extend_from_slice(self.pin.as_bytes());
        key_material.extend_from_slice(&self.nonce_a);
        key_material.extend_from_slice(&self.nonce_b);

        let mut mac = <HmacSha256 as Mac>::new_from_slice(&key_material)
            .expect("HMAC accepts keys of any length");
        mac.update(&self.initiator_fp);
        mac.update(&self.receiver_fp);

        if mac.verify_slice(proof).is_ok() {
            return Ok(true);
        }

        self.failed_attempts = self.failed_attempts.saturating_add(1);
        if self.failed_attempts >= PAIR_MAX_ATTEMPTS {
            self.locked_until = Some(Instant::now() + Duration::from_secs(PAIR_LOCKOUT_SECS));
        }
        Ok(false)
    }
}

/// Server-wide pairing gate enforcing session_id matching and brute-force lockout
/// across all TCP connections and PairRequest attempts.
pub struct GlobalPairingGate {
    inner: Mutex<GlobalPairingInner>,
}

struct GlobalPairingInner {
    failed_attempts: u8,
    locked_until: Option<Instant>,
    active_session: Option<(Uuid, PairingResponder)>,
}

impl Default for GlobalPairingGate {
    fn default() -> Self {
        Self::new()
    }
}

impl GlobalPairingGate {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(GlobalPairingInner {
                failed_attempts: 0,
                locked_until: None,
                active_session: None,
            }),
        }
    }

    fn check_locked(inner: &mut GlobalPairingInner) -> Result<()> {
        if let Some(until) = inner.locked_until {
            if Instant::now() < until {
                return Err(anyhow!("pairing locked after too many failed attempts"));
            }
            inner.locked_until = None;
            inner.failed_attempts = 0;
        }
        Ok(())
    }

    pub fn start_session(
        &self,
        pin: String,
        nonce_a: [u8; 16],
        nonce_b: [u8; 16],
        initiator_fp: [u8; 32],
        receiver_fp: [u8; 32],
    ) -> Result<Uuid> {
        let mut g = self.inner.lock().unwrap();
        Self::check_locked(&mut g)?;
        let session_id = Uuid::new_v4();
        let resp = PairingResponder::new(pin, nonce_a, nonce_b, initiator_fp, receiver_fp);
        g.active_session = Some((session_id, resp));
        Ok(session_id)
    }

    pub fn verify_session(&self, session_id: Uuid, proof: &[u8; 32]) -> Result<bool> {
        let mut g = self.inner.lock().unwrap();
        Self::check_locked(&mut g)?;
        let Some((active_id, ref mut resp)) = g.active_session else {
            return Err(anyhow!("no active pairing session"));
        };
        if active_id != session_id {
            return Err(anyhow!("pairing session_id mismatch"));
        }
        match resp.verify(proof) {
            Ok(true) => {
                g.failed_attempts = 0;
                g.locked_until = None;
                g.active_session = None;
                Ok(true)
            }
            Ok(false) => {
                g.failed_attempts = g.failed_attempts.saturating_add(1);
                if g.failed_attempts >= PAIR_MAX_ATTEMPTS {
                    g.locked_until = Some(Instant::now() + Duration::from_secs(PAIR_LOCKOUT_SECS));
                    g.active_session = None;
                    return Err(anyhow!("pairing locked after too many failed attempts"));
                }
                Ok(false)
            }
            Err(e) => {
                g.active_session = None;
                Err(e)
            }
        }
    }

    pub fn clear_active_session(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.active_session = None;
        }
    }
}

#[derive(Debug)]
struct TofuCertVerifier {
    supported: WebPkiSupportedAlgorithms,
}

impl TofuCertVerifier {
    #[allow(deprecated)]
    fn new() -> Self {
        ensure_crypto_provider();
        Self {
            supported: rustls::crypto::ring::default_provider().signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for TofuCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, TlsError> {
        if end_entity.is_empty() {
            return Err(TlsError::NoCertificatesPresented);
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.supported)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.supported)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported.supported_schemes()
    }
}

impl ClientCertVerifier for TofuCertVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, TlsError> {
        if end_entity.is_empty() {
            return Err(TlsError::NoCertificatesPresented);
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.supported)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.supported)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported.supported_schemes()
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn offer_client_auth(&self) -> bool {
        true
    }
}

pub struct TlsConfigPair {
    pub server: Arc<ServerConfig>,
    pub client: Arc<ClientConfig>,
}

#[allow(deprecated)]
pub fn build_tls_configs(identity: &DeviceIdentity) -> Result<TlsConfigPair> {
    ensure_crypto_provider();
    let verifier = Arc::new(TofuCertVerifier::new());

    let cert = CertificateDer::from(identity.cert_der.clone());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key_der.clone()));

    let server = ServerConfig::builder()
        .with_client_cert_verifier(verifier.clone())
        .with_single_cert(vec![cert.clone()], key.clone_key())
        .context("build rustls ServerConfig")?;

    let client = ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(vec![cert], key)
        .context("build rustls ClientConfig")?;

    Ok(TlsConfigPair {
        server: Arc::new(server),
        client: Arc::new(client),
    })
}
