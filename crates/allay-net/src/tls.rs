use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use allay_proto::{ALPN, Fingerprint, PAIRING_ALPN};
use rcgen::{CertificateParams, KeyPair};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, aws_lc_rs};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::version::TLS13;
use rustls::{
    ClientConfig, ConnectionCommon, DigitallySignedStruct, DistinguishedName, ServerConfig,
    SignatureScheme,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector, client, server};

use crate::DEFAULT_PORT;

/// How long connecting or a handshake may take.
const SETUP_TIMEOUT: Duration = Duration::from_secs(10);

/// What a connection is for. Each has its own ALPN identifier, so one side
/// cannot be led into the wrong protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Sending files.
    Transfer,
    /// Pairing two devices.
    Pairing,
}

impl Purpose {
    fn alpn(self) -> &'static [u8] {
        match self {
            Self::Transfer => ALPN,
            Self::Pairing => PAIRING_ALPN,
        }
    }
}

/// A secured connection.
#[derive(Debug)]
pub struct Connection<S> {
    /// The encrypted stream.
    pub stream: S,
    /// Key the other side proved it holds. Not necessarily a trusted one.
    pub peer: Fingerprint,
    /// A secret unique to this connection, equal at both ends.
    pub binding: [u8; 32],
    /// What it was opened for.
    pub purpose: Purpose,
}

/// Reads who the other side is, and the session secret, from a finished
/// handshake.
fn session<Data>(state: &ConnectionCommon<Data>) -> io::Result<(Fingerprint, [u8; 32])> {
    let certificate = state
        .peer_certificates()
        .and_then(|certificates| certificates.first())
        .ok_or_else(|| io::Error::other("the other side sent no certificate"))?;
    let peer = fingerprint_of(certificate).map_err(io::Error::other)?;
    let binding = state
        .export_keying_material([0; 32], b"EXPORTER-allay-pairing", None)
        .map_err(io::Error::other)?;
    Ok((peer, binding))
}

/// A key pair and the certificate that presents it.
pub struct Identity {
    certificate: CertificateDer<'static>,
    key: Vec<u8>,
    fingerprint: Fingerprint,
}

impl Identity {
    /// A new random private key, in PKCS#8 form, to be kept secret.
    pub fn generate_key() -> io::Result<Vec<u8>> {
        Ok(KeyPair::generate()
            .map_err(io::Error::other)?
            .serialize_der())
    }

    /// The identity of a stored private key. The certificate is made anew, but
    /// the fingerprint depends on the key alone.
    pub fn from_key(key: Vec<u8>) -> io::Result<Self> {
        let pair = KeyPair::try_from(key.as_slice()).map_err(io::Error::other)?;
        let certificate = CertificateParams::new(vec!["allay".to_owned()])
            .and_then(|params| params.self_signed(&pair))
            .map_err(io::Error::other)?
            .der()
            .clone();
        let fingerprint = fingerprint_of(&certificate).map_err(io::Error::other)?;
        Ok(Self {
            certificate,
            key,
            fingerprint,
        })
    }

    /// What identifies this device to others.
    pub fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }

    fn certificate_and_key(&self) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        (
            vec![self.certificate.clone()],
            PrivateKeyDer::Pkcs8(self.key.clone().into()),
        )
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

/// Accepts connections.
pub struct Listener {
    tcp: TcpListener,
    acceptor: TlsAcceptor,
    purposes: Vec<Purpose>,
}

impl Listener {
    /// Listens on every interface for the given `purposes`. Port 0 picks a free
    /// one.
    pub async fn bind(port: u16, identity: &Identity, purposes: &[Purpose]) -> io::Result<Self> {
        let provider = provider();
        let verifier = Arc::new(AnyClient {
            algorithms: provider.signature_verification_algorithms,
        });
        let (certificates, key) = identity.certificate_and_key();
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&TLS13])
            .and_then(|config| {
                config
                    .with_client_cert_verifier(verifier)
                    .with_single_cert(certificates, key)
            })
            .map_err(io::Error::other)?;
        config.alpn_protocols = purposes.iter().map(|p| p.alpn().to_vec()).collect();
        config.send_tls13_tickets = 0;

        // The IPv6 wildcard also accepts IPv4 on Linux.
        let tcp = match TcpListener::bind((IpAddr::V6(Ipv6Addr::UNSPECIFIED), port)).await {
            Ok(tcp) => tcp,
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => return Err(e),
            Err(_) => TcpListener::bind((IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)).await?,
        };
        let acceptor = TlsAcceptor::from(Arc::new(config));
        Ok(Self {
            tcp,
            acceptor,
            purposes: purposes.to_vec(),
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
            purposes: self.purposes.clone(),
        })
    }
}

/// A connection that has not completed its handshake.
pub struct Pending {
    tcp: TcpStream,
    peer: SocketAddr,
    acceptor: TlsAcceptor,
    purposes: Vec<Purpose>,
}

impl Pending {
    /// Address of the other side.
    pub fn address(&self) -> SocketAddr {
        SocketAddr::new(self.peer.ip().to_canonical(), self.peer.port())
    }

    /// Secures the connection.
    pub async fn handshake(self) -> io::Result<Connection<server::TlsStream<TcpStream>>> {
        self.tcp.set_nodelay(true)?;
        let stream = timeout(SETUP_TIMEOUT, self.acceptor.accept(self.tcp)).await??;
        let spoken = stream.get_ref().1.alpn_protocol();
        let purpose = self
            .purposes
            .iter()
            .copied()
            .find(|purpose| spoken == Some(purpose.alpn()))
            .ok_or_else(|| io::Error::other("the other side does not speak this protocol"))?;
        let (peer, binding) = session(stream.get_ref().1)?;
        Ok(Connection {
            stream,
            peer,
            binding,
            purpose,
        })
    }
}

/// Connects to `address` (`host` or `host:port`).
///
/// With `expected`, any other key is refused during the handshake. Without it,
/// the caller must check [`Connection::peer`] before trusting the connection
/// with anything.
pub async fn connect(
    address: &str,
    identity: &Identity,
    purpose: Purpose,
    expected: Option<Fingerprint>,
) -> io::Result<Connection<client::TlsStream<TcpStream>>> {
    let provider = provider();
    let verifier = Arc::new(Server {
        expected,
        algorithms: provider.signature_verification_algorithms,
    });
    let (certificates, key) = identity.certificate_and_key();
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(certificates, key)
        .map_err(io::Error::other)?;
    config.alpn_protocols = vec![purpose.alpn().to_vec()];

    let tcp = timeout(SETUP_TIMEOUT, TcpStream::connect(with_port(address))).await??;
    tcp.set_nodelay(true)?;
    // Ignored by the verifier: identity comes from the key alone.
    let name = ServerName::try_from("allay").map_err(io::Error::other)?;
    let connector = TlsConnector::from(Arc::new(config));
    let stream = timeout(SETUP_TIMEOUT, connector.connect(name, tcp)).await??;
    let (peer, binding) = session(stream.get_ref().1)?;
    Ok(Connection {
        stream,
        peer,
        binding,
        purpose,
    })
}

/// Tries every address as it arrives on `candidates`, all at once, and returns
/// the first that proves to hold the `expected` key, with its address.
///
/// Fails once the channel is closed and every attempt has.
pub async fn connect_first(
    mut candidates: mpsc::Receiver<String>,
    identity: Arc<Identity>,
    expected: Fingerprint,
) -> io::Result<(Connection<client::TlsStream<TcpStream>>, String)> {
    let mut attempts = JoinSet::new();
    let mut tried = std::collections::HashSet::new();
    let mut open = true;
    let mut last = io::Error::new(io::ErrorKind::NotFound, "no address is known");

    loop {
        tokio::select! {
            candidate = candidates.recv(), if open => match candidate {
                Some(address) if tried.insert(address.clone()) => {
                    let identity = identity.clone();
                    attempts.spawn(async move {
                        let expected = Some(expected);
                        connect(&address, &identity, Purpose::Transfer, expected)
                            .await
                            .map(|connection| (connection, address))
                    });
                }
                Some(_) => {}
                None => open = false,
            },
            Some(attempt) = attempts.join_next() => match attempt {
                Ok(Ok(connected)) => return Ok(connected),
                Ok(Err(error)) => last = error,
                Err(error) => last = io::Error::other(error),
            },
            else => return Err(last),
        }
    }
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

/// Checks the server's key, if one is expected.
#[derive(Debug)]
struct Server {
    expected: Option<Fingerprint>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Server {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let actual = fingerprint_of(end_entity)?;
        if self.expected.is_some_and(|expected| expected != actual) {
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

    /// Proves that the peer holds the private key of its certificate.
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

/// Requires a client certificate and proof of its key, whoever it belongs to.
/// Trust is decided afterwards from the fingerprint.
#[derive(Debug)]
struct AnyClient {
    algorithms: WebPkiSupportedAlgorithms,
}

impl ClientCertVerifier for AnyClient {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        fingerprint_of(end_entity)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is not supported".into()))
    }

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

    fn run<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn identity() -> Identity {
        Identity::from_key(Identity::generate_key().unwrap()).unwrap()
    }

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

    #[test]
    fn a_stored_key_keeps_its_fingerprint() {
        let key = Identity::generate_key().unwrap();
        let first = Identity::from_key(key.clone()).unwrap().fingerprint();
        assert_eq!(first, Identity::from_key(key).unwrap().fingerprint());
        assert_ne!(first, identity().fingerprint());
    }

    #[test]
    fn both_sides_learn_who_the_other_is() {
        run(async {
            let (server_id, client_id) = (identity(), identity());
            let listener = Listener::bind(0, &server_id, &[Purpose::Transfer])
                .await
                .unwrap();
            let address = format!("127.0.0.1:{}", listener.port().unwrap());

            let server = async {
                let mut connection = listener.accept().await?.handshake().await?;
                let mut got = [0; 5];
                connection.stream.read_exact(&mut got).await?;
                assert_eq!(&got, b"hello");
                Ok::<_, io::Error>((connection.peer, connection.binding))
            };
            let client = async {
                let expected = Some(server_id.fingerprint());
                let mut connection =
                    connect(&address, &client_id, Purpose::Transfer, expected).await?;
                let group = connection
                    .stream
                    .get_ref()
                    .1
                    .negotiated_key_exchange_group();
                assert_eq!(
                    group.map(|group| group.name()),
                    Some(rustls::NamedGroup::X25519MLKEM768)
                );
                connection.stream.write_all(b"hello").await?;
                connection.stream.flush().await?;
                Ok::<_, io::Error>((connection.peer, connection.binding))
            };
            let (server, client) = tokio::join!(server, client);
            let (seen_by_server, seen_by_client) = (server.unwrap(), client.unwrap());
            assert_eq!(seen_by_server.0, client_id.fingerprint());
            assert_eq!(seen_by_client.0, server_id.fingerprint());
            assert_eq!(seen_by_server.1, seen_by_client.1);
        });
    }

    /// The error from connecting, with the listener running.
    fn refused(server: Purpose, client: Purpose, expected: Option<Fingerprint>) -> String {
        run(async {
            let listener = Listener::bind(0, &identity(), &[server]).await.unwrap();
            let address = format!("127.0.0.1:{}", listener.port().unwrap());
            let client_id = identity();
            let accept = async { listener.accept().await?.handshake().await.map(|_| ()) };
            let connect = connect(&address, &client_id, client, expected);
            let (accepted, connected) = tokio::join!(accept, connect);
            assert!(accepted.is_err());
            connected.expect_err("connected").to_string()
        })
    }

    #[test]
    fn refuses_any_other_key() {
        let other = identity().fingerprint();
        let error = refused(Purpose::Transfer, Purpose::Transfer, Some(other));
        assert!(error.contains("fingerprint"), "{error}");
    }

    #[test]
    fn finds_the_right_key_among_addresses() {
        run(async {
            let (wanted, other, client) = (identity(), identity(), Arc::new(identity()));
            let right = Listener::bind(0, &wanted, &[Purpose::Transfer])
                .await
                .unwrap();
            let wrong = Listener::bind(0, &other, &[Purpose::Transfer])
                .await
                .unwrap();
            let address = |l: &Listener| format!("127.0.0.1:{}", l.port().unwrap());
            let serve = |listener: Listener| async move {
                loop {
                    let _ = listener.accept().await.unwrap().handshake().await;
                }
            };
            let (sender, candidates) = mpsc::channel(8);
            for candidate in [address(&wrong), "127.0.0.1:1".to_owned(), address(&right)] {
                sender.send(candidate).await.unwrap();
            }
            drop(sender);
            let expected = address(&right);

            tokio::select! {
                found = connect_first(candidates, client, wanted.fingerprint()) => {
                    assert_eq!(found.unwrap().1, expected);
                }
                _ = serve(right) => unreachable!(),
                _ = serve(wrong) => unreachable!(),
            }

            let (sender, candidates) = mpsc::channel(1);
            drop(sender);
            let nothing = connect_first(candidates, Arc::new(identity()), wanted.fingerprint());
            assert!(nothing.await.is_err());
        });
    }

    #[test]
    fn keeps_pairing_and_transfers_apart() {
        refused(Purpose::Transfer, Purpose::Pairing, None);
        refused(Purpose::Pairing, Purpose::Transfer, None);
    }
}
