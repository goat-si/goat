//! QUIC for the mobile session: TLS 1.3 only, the host certificate pinned by its SHA-256 (learned at
//! pairing, no certificate authority), 0-RTT limited to idempotent frames, three priority streams and
//! connection migration through [MobileQuicClient::rebind].
//!
//! The host side awaits the full handshake before it reads any stream ([accept]): a replayed 0-RTT
//! flight never completes a handshake, so the host never acts on replayed data. The client side sends
//! only frames marked idempotent before the handshake is confirmed ([EarlySession::may_send]).

use crate::fallback::QuicAttemptError;
use crate::frame::{self, DecodeLimits, Frame, FrameError, HEADER_LEN, Header, StreamId};
use quinn::{Connection, Endpoint, RecvStream, SendStream};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// ALPN of the mobile transport.
pub const ALPN: &[u8] = b"goat2-mt/1";
/// QUIC idle timeout; keep-alives every third of it.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Configuration or I/O failure.
#[derive(Debug, thiserror::Error)]
pub enum QuicError {
    #[error("tls: {0}")]
    Tls(#[from] rustls::Error),
    #[error("quic crypto: {0}")]
    Crypto(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("frame: {0}")]
    Frame(#[from] FrameError),
    #[error("stream: {0}")]
    Stream(String),
}

#[allow(deprecated)] // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut config = quinn::TransportConfig::default();
    config.max_idle_timeout(Some(
        IDLE_TIMEOUT
            .try_into()
            .expect("30 s is a valid idle timeout"),
    ));
    config.keep_alive_interval(Some(IDLE_TIMEOUT / 3));
    Arc::new(config)
}

/// The pin of a certificate: SHA-256 of its DER bytes.
pub fn cert_pin(cert_der: &[u8]) -> [u8; 32] {
    Sha256::digest(cert_der).into()
}

/// The host's QUIC server configuration (TLS 1.3, ALPN [ALPN], 0-RTT allowed).
pub fn host_server_config(
    cert_der: Vec<u8>,
    pkcs8_key_der: Vec<u8>,
) -> Result<quinn::ServerConfig, QuicError> {
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert_der)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pkcs8_key_der)),
        )?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    // QUIC requires 0 or u32::MAX; the host reads only after the full handshake ([accept]).
    tls.max_early_data_size = u32::MAX;
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls)
        .map_err(|e| QuicError::Crypto(e.to_string()))?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(transport());
    config.migration(true);
    Ok(config)
}

/// The phone's QUIC client configuration: TLS 1.3 only, the host certificate pinned.
pub fn mobile_client_config(
    pinned_cert_sha256: [u8; 32],
) -> Result<quinn::ClientConfig, QuicError> {
    let provider = provider();
    let verifier = Arc::new(PinnedHostCert {
        pin: pinned_cert_sha256,
        provider: provider.clone(),
    });
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.enable_early_data = true;
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls)
        .map_err(|e| QuicError::Crypto(e.to_string()))?;
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(transport());
    Ok(config)
}

/// Accepts exactly the pinned certificate and checks the handshake signature with it.
#[derive(Debug)]
struct PinnedHostCert {
    pin: [u8; 32],
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedHostCert {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let got = cert_pin(end_entity);
        // Constant time: the pin is not secret, but there is no reason to leak a prefix match.
        let diff = got
            .iter()
            .zip(self.pin.iter())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b));
        if diff == 0 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls13RequiredForQuic,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// The host's endpoint.
pub fn host_endpoint(config: quinn::ServerConfig, addr: SocketAddr) -> Result<Endpoint, QuicError> {
    Ok(Endpoint::server(config, addr)?)
}

/// Accepts the next connection after its full handshake (never as 0.5-RTT), so replayed 0-RTT data
/// is never read. `None` when the endpoint closed.
pub async fn accept(endpoint: &Endpoint) -> Option<Result<Connection, QuicError>> {
    let incoming = endpoint.accept().await?;
    Some(match incoming.await {
        Ok(conn) => Ok(conn),
        Err(e) => Err(QuicError::Stream(e.to_string())),
    })
}

/// The phone's endpoint and its configuration.
pub struct MobileQuicClient {
    endpoint: Endpoint,
    config: quinn::ClientConfig,
}

impl MobileQuicClient {
    /// Binds a UDP socket. A refused bind means UDP is blocked here.
    pub fn bind(local: SocketAddr, config: quinn::ClientConfig) -> Result<Self, QuicAttemptError> {
        let endpoint =
            Endpoint::client(local).map_err(|e| QuicAttemptError::UdpBlocked(e.to_string()))?;
        Ok(Self { endpoint, config })
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.endpoint.local_addr()
    }

    /// Connection migration: moves every connection of this endpoint to a new UDP socket (a new
    /// network path after a Wi-Fi/cellular change) without a new handshake.
    pub fn rebind(&self, socket: std::net::UdpSocket) -> std::io::Result<()> {
        self.endpoint.rebind(socket)
    }

    /// Connects; resumes into 0-RTT when a session ticket from an earlier connection allows it.
    pub async fn connect(
        &self,
        addr: SocketAddr,
        server_name: &str,
    ) -> Result<EarlySession, QuicAttemptError> {
        let connecting = self
            .endpoint
            .connect_with(self.config.clone(), addr, server_name)
            .map_err(|e| QuicAttemptError::Handshake(e.to_string()))?;
        match connecting.into_0rtt() {
            Ok((conn, accepted)) => Ok(EarlySession {
                conn,
                zero_rtt: Some(accepted),
                confirmed: false,
                sent_early: Vec::new(),
            }),
            Err(connecting) => {
                let conn = connecting.await.map_err(classify)?;
                Ok(EarlySession {
                    conn,
                    zero_rtt: None,
                    confirmed: true,
                    sent_early: Vec::new(),
                })
            }
        }
    }

    /// Closes the endpoint and waits for its connections to finish closing.
    pub async fn shutdown(&self) {
        self.endpoint.close(0u32.into(), b"bye");
        self.endpoint.wait_idle().await;
    }
}

fn classify(error: quinn::ConnectionError) -> QuicAttemptError {
    match error {
        quinn::ConnectionError::TimedOut => QuicAttemptError::Handshake("timed out".into()),
        other => QuicAttemptError::Handshake(other.to_string()),
    }
}

/// What became of the 0-RTT data.
#[derive(Debug, PartialEq, Eq)]
pub enum ZeroRtt {
    /// No 0-RTT was attempted (full handshake).
    NotUsed,
    /// The host took the early data.
    Accepted,
    /// The host refused it: the streams opened early are gone; open them again and resend these.
    Rejected(Vec<Frame>),
}

/// A client connection that may still be in 0-RTT.
pub struct EarlySession {
    pub conn: Connection,
    zero_rtt: Option<quinn::ZeroRttAccepted>,
    confirmed: bool,
    sent_early: Vec<Frame>,
}

impl EarlySession {
    /// Whether the connection is sending 0-RTT data (handshake not confirmed yet).
    pub fn is_early(&self) -> bool {
        !self.confirmed
    }

    /// Before the handshake is confirmed only idempotent frames may go out.
    pub fn may_send(&self, frame: &Frame) -> bool {
        self.confirmed || frame.idempotent
    }

    /// Writes a frame, refusing a non-idempotent one during 0-RTT. Early frames are remembered in
    /// case the host rejects the early data.
    pub async fn send(
        &mut self,
        stream: &mut SendStream,
        frame: &Frame,
        compress: bool,
    ) -> Result<(), QuicError> {
        if !self.may_send(frame) {
            return Err(QuicError::Stream(
                "non-idempotent frame before the handshake is confirmed".into(),
            ));
        }
        write_frame(stream, frame, compress).await?;
        if !self.confirmed {
            self.sent_early.push(frame.clone());
        }
        Ok(())
    }

    /// Waits for the handshake; after it every frame may go out.
    pub async fn confirm(&mut self) -> ZeroRtt {
        let Some(accepted) = self.zero_rtt.take() else {
            self.confirmed = true;
            return ZeroRtt::NotUsed;
        };
        let ok = accepted.await;
        self.confirmed = true;
        let early = std::mem::take(&mut self.sent_early);
        if ok {
            ZeroRtt::Accepted
        } else {
            ZeroRtt::Rejected(early)
        }
    }
}

/// QUIC stream priority of each class: control above VT deltas above bulk.
pub fn priority(stream: StreamId) -> i32 {
    match stream {
        StreamId::Control => 2,
        StreamId::VtDelta => 1,
        StreamId::Bulk => 0,
    }
}

/// One bidirectional QUIC stream per class.
pub struct PriorityStreams {
    pub control: (SendStream, RecvStream),
    pub vt: (SendStream, RecvStream),
    pub bulk: (SendStream, RecvStream),
}

/// Opens the three streams; each starts with its one-byte class so the host can tell them apart.
pub async fn open_priority_streams(conn: &Connection) -> Result<PriorityStreams, QuicError> {
    let open = async |class: StreamId| -> Result<(SendStream, RecvStream), QuicError> {
        let (mut send, recv) = conn
            .open_bi()
            .await
            .map_err(|e| QuicError::Stream(e.to_string()))?;
        send.set_priority(priority(class))
            .map_err(|e| QuicError::Stream(e.to_string()))?;
        send.write_all(&[class as u8])
            .await
            .map_err(|e| QuicError::Stream(e.to_string()))?;
        Ok((send, recv))
    };
    Ok(PriorityStreams {
        control: open(StreamId::Control).await?,
        vt: open(StreamId::VtDelta).await?,
        bulk: open(StreamId::Bulk).await?,
    })
}

/// Accepts the three streams in any order; a repeated or unknown class closes the connection.
pub async fn accept_priority_streams(conn: &Connection) -> Result<PriorityStreams, QuicError> {
    let (mut control, mut vt, mut bulk) = (None, None, None);
    for _ in 0..3 {
        let (send, mut recv) = conn
            .accept_bi()
            .await
            .map_err(|e| QuicError::Stream(e.to_string()))?;
        let mut class = [0u8; 1];
        recv.read_exact(&mut class)
            .await
            .map_err(|e| QuicError::Stream(e.to_string()))?;
        let class = StreamId::from_u8(class[0]).ok_or(FrameError::UnknownStream(class[0]))?;
        send.set_priority(priority(class))
            .map_err(|e| QuicError::Stream(e.to_string()))?;
        let slot = match class {
            StreamId::Control => &mut control,
            StreamId::VtDelta => &mut vt,
            StreamId::Bulk => &mut bulk,
        };
        if slot.replace((send, recv)).is_some() {
            return Err(QuicError::Stream("stream class opened twice".into()));
        }
    }
    match (control, vt, bulk) {
        (Some(control), Some(vt), Some(bulk)) => Ok(PriorityStreams { control, vt, bulk }),
        _ => Err(QuicError::Stream("missing stream class".into())),
    }
}

/// Writes one SchemaBinary frame.
pub async fn write_frame(
    stream: &mut SendStream,
    frame: &Frame,
    compress: bool,
) -> Result<(), QuicError> {
    let bytes = frame::encode(frame, compress)?;
    stream
        .write_all(&bytes)
        .await
        .map_err(|e| QuicError::Stream(e.to_string()))
}

/// Reads one frame: the header is checked against `limits` before the payload is read, so a peer
/// cannot make this side buffer more than the cap. `None` at a clean end of stream.
pub async fn read_frame(
    stream: &mut RecvStream,
    limits: DecodeLimits,
) -> Result<Option<Frame>, QuicError> {
    let mut head = [0u8; HEADER_LEN];
    match stream.read_exact(&mut head).await {
        Ok(()) => {}
        Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
        Err(e) => return Err(QuicError::Stream(e.to_string())),
    }
    let header = Header::parse(&head, limits)?;
    let mut wire = vec![0u8; header.wire_len];
    stream
        .read_exact(&mut wire)
        .await
        .map_err(|e| QuicError::Stream(e.to_string()))?;
    Ok(Some(header.decode_payload(&wire)?))
}
