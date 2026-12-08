use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use allay_proto::ALPN;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, aws_lc_rs};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::version::TLS13;
use rustls::{ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector, client, server};

use crate::{DEFAULT_PORT, Fingerprint};

/// How long connecting or a handshake may take.
const SETUP_TIMEOUT: Duration = Duration::from_secs(10);

/// A key pair and certificate for receiving.
pub struct Identity {
    certificate: CertificateDer<'static>,
    key: Vec<u8>,
    fingerprint: Fingerprint,
}

impl Identity {
    /// Creates a new random identity.
    pub fn generate() -> io::Result<Self> {
        let made = rcgen::generate_simple_self_signed(vec!["allay".to_owned()])
            .map_err(io::Error::other)?;
        let certificate = made.cert.der().clone();
        let fingerprint = fingerprint_of(&certificate).map_err(io::Error::other)?;
        Ok(Self {
            certificate,
            key: made.signing_key.serialize_der(),
            fingerprint,
        })
    }

    /// What a sender needs in order to trust this identity.
    pub fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }
}

fn fingerprint_of(certificate: &CertificateDer<'_>) -> Result<Fingerprint, rustls::Error> {
    let parsed = ParsedCertificate::try_from(certificate)?;
    let key = parsed.subject_public_key_info();
    let hash = ::aws_lc_rs::digest::digest(&::aws_lc_rs::digest::SHA256, &key);
    let mut print = [0; 32];
    print.copy_from_slice(hash.as_ref());
    Ok(Fingerprint(print))
}

fn provider() -> Arc<CryptoProvider> {
    // Prefers the post-quantum hybrid X25519MLKEM768, see docs/decisions/0005.
    Arc::new(aws_lc_rs::default_provider())
}

/// Accepts connections from senders.
pub struct Listener {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
}

impl Listener {
    /// Listens on every interface. Port 0 picks a free one.
    pub async fn bind(port: u16, identity: &Identity) -> io::Result<Self> {
        let key = PrivateKeyDer::Pkcs8(identity.key.clone().into());
        let mut config = ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&TLS13])
            .and_then(|config| {
                config
                    .with_no_client_auth()
                    .with_single_cert(vec![identity.certificate.clone()], key)
            })
            .map_err(io::Error::other)?;
        config.alpn_protocols = vec![ALPN.to_vec()];
        config.send_tls13_tickets = 0;

        // The IPv6 wildcard also accepts IPv4 on Linux.
        let tcp = match TcpListener::bind((IpAddr::V6(Ipv6Addr::UNSPECIFIED), port)).await {
            Ok(tcp) => tcp,
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => return Err(e),
            Err(_) => TcpListener::bind((IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)).await?,
        };
        Ok(Self {
            tcp,
            acceptor: TlsAcceptor::from(Arc::new(config)),
        })
    }

    /// The port actually listened on.
    pub fn port(&self) -> io::Result<u16> {
        Ok(self.tcp.local_addr()?.port())
    }

    /// Waits for a connection.
    pub async fn accept(&self) -> io::Result<Pending> {
        let (tcp, peer) = self.tcp.accept().await?;
        Ok(Pending {
            tcp,
            peer,
            acceptor: self.acceptor.clone(),
        })
    }
}

/// A connection that has not completed its handshake.
pub struct Pending {
    tcp: TcpStream,
    peer: SocketAddr,
    acceptor: TlsAcceptor,
}

impl Pending {
    /// Address of the other side.
    pub fn peer(&self) -> SocketAddr {
        SocketAddr::new(self.peer.ip().to_canonical(), self.peer.port())
    }

    /// Secures the connection.
    pub async fn handshake(self) -> io::Result<server::TlsStream<TcpStream>> {
        self.tcp.set_nodelay(true)?;
        let stream = timeout(SETUP_TIMEOUT, self.acceptor.accept(self.tcp)).await??;
        if stream.get_ref().1.alpn_protocol() != Some(ALPN) {
            return Err(io::Error::other("the other side does not speak Allay"));
        }
        Ok(stream)
    }
}

/// Connects to `address` (`host` or `host:port`), trusting only `expected`.
pub async fn connect(
    address: &str,
    expected: Fingerprint,
) -> io::Result<client::TlsStream<TcpStream>> {
    let provider = provider();
    let verifier = Arc::new(Pinned {
        expected,
        algorithms: provider.signature_verification_algorithms,
    });
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.alpn_protocols = vec![ALPN.to_vec()];

    let tcp = timeout(SETUP_TIMEOUT, TcpStream::connect(with_port(address))).await??;
    tcp.set_nodelay(true)?;
    // Ignored by the verifier: identity comes from the fingerprint alone.
    let name = ServerName::try_from("allay").map_err(io::Error::other)?;
    let connector = TlsConnector::from(Arc::new(config));
    timeout(SETUP_TIMEOUT, connector.connect(name, tcp)).await?
}

/// Adds the default port to an address that has none.
fn with_port(address: &str) -> String {
    if address.parse::<SocketAddr>().is_ok() {
        return address.to_owned();
    }
    if let Ok(ip) = address.parse::<IpAddr>() {
        return SocketAddr::new(ip, DEFAULT_PORT).to_string();
    }
    match address.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') && port.parse::<u16>().is_ok() => {
            address.to_owned()
        }
        _ => format!("{address}:{DEFAULT_PORT}"),
    }
}

/// Accepts the one public key with the expected fingerprint.
#[derive(Debug)]
struct Pinned {
    expected: Fingerprint,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let actual = fingerprint_of(end_entity)?;
        if actual != self.expected {
            return Err(rustls::Error::General(format!(
                "the receiver's fingerprint is {actual}, not the expected one"
            )));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is not supported".into()))
    }

    /// Proves that the peer holds the private key of the pinned certificate.
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn completes_addresses() {
        for (given, full) in [
            ("laptop", "laptop:47657"),
            ("laptop:9", "laptop:9"),
            ("10.0.0.2", "10.0.0.2:47657"),
            ("10.0.0.2:9", "10.0.0.2:9"),
            ("fe80::1", "[fe80::1]:47657"),
            ("[::1]:9", "[::1]:9"),
        ] {
            assert_eq!(with_port(given), full);
        }
    }

    fn exchange(expected: Option<Fingerprint>) -> io::Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let identity = Identity::generate()?;
            let listener = Listener::bind(0, &identity).await?;
            let address = format!("127.0.0.1:{}", listener.port()?);
            let expected = expected.unwrap_or(identity.fingerprint());

            let server = async {
                let mut stream = listener.accept().await?.handshake().await?;
                let mut got = [0; 5];
                stream.read_exact(&mut got).await?;
                Ok::<_, io::Error>(got)
            };
            let client = async {
                let mut stream = connect(&address, expected).await?;
                let group = stream.get_ref().1.negotiated_key_exchange_group();
                assert_eq!(
                    group.map(|group| group.name()),
                    Some(rustls::NamedGroup::X25519MLKEM768)
                );
                stream.write_all(b"hello").await?;
                stream.flush().await
            };
            let (server, client) = tokio::join!(server, client);
            client?;
            assert_eq!(&server?, b"hello");
            Ok(())
        })
    }

    #[test]
    fn connects_to_the_expected_key() {
        exchange(None).unwrap();
    }

    #[test]
    fn refuses_any_other_key() {
        let other = Identity::generate().unwrap().fingerprint();
        let error = exchange(Some(other)).unwrap_err();
        assert!(error.to_string().contains("fingerprint"), "{error}");
    }
}
