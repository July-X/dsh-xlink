use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error, ServerConfig, ServerConnection,
    SignatureScheme, StreamOwned,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

const MAX_FRAME: usize = 64 * 1024;
const ALPN: &[u8] = b"xlink-sender/1";
pub(super) const MAX_FILES: usize = 32;
pub(super) const MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(super) struct Identity {
    cert: Vec<u8>,
    key: Vec<u8>,
}

pub(super) fn fingerprint(cert: &[u8]) -> Result<String, Error> {
    use x509_parser::prelude::FromDer;
    let (remaining, cert) = x509_parser::certificate::X509Certificate::from_der(cert)
        .map_err(|_| Error::General("invalid device certificate".into()))?;
    if !remaining.is_empty() {
        return Err(Error::General("invalid device certificate".into()));
    }
    Ok(crate::shell::digest::hex(
        ring::digest::digest(&ring::digest::SHA256, cert.public_key().raw).as_ref(),
    ))
}

pub(super) fn device(id: &str) -> String {
    // 短 id 不 panic：历史里旧记录可能没有 peer 字段（空串），显示层会拿它兜底。
    format!("XL-{}", id.get(..8).unwrap_or(id).to_ascii_uppercase())
}

impl Identity {
    pub(super) fn new() -> Result<Self, String> {
        let generated = rcgen::generate_simple_self_signed(vec!["xlink.invalid".into()])
            .map_err(|_| "无法生成设备密钥")?;
        Ok(Self {
            cert: generated.cert.der().to_vec(),
            key: generated.key_pair.serialize_der(),
        })
    }
    pub(super) fn id(&self) -> Result<String, String> {
        fingerprint(&self.cert).map_err(|_| "设备证书无效".into())
    }
    fn chain(&self) -> Vec<CertificateDer<'static>> {
        vec![self.cert.clone().into()]
    }
    fn key(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.key.clone()).into()
    }
    pub(super) fn server(&self) -> Result<Arc<ServerConfig>, Error> {
        let mut cfg =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS13])?
                .with_client_cert_verifier(Arc::new(PeerProof(None)))
                .with_single_cert(self.chain(), self.key())?;
        cfg.alpn_protocols = vec![ALPN.to_vec()];
        cfg.send_tls13_tickets = 0;
        Ok(Arc::new(cfg))
    }
    pub(super) fn connect(
        &self,
        socket: TcpStream,
        pin: &str,
    ) -> io::Result<StreamOwned<ClientConnection, TcpStream>> {
        self.connect_known(socket, vec![pin.to_owned()])
            .map(|(_, stream)| stream)
    }
    pub(super) fn connect_known(
        &self,
        socket: TcpStream,
        pins: Vec<String>,
    ) -> io::Result<(String, StreamOwned<ClientConnection, TcpStream>)> {
        self.connect_with_pins(socket, Some(pins))
    }

    pub(super) fn connect_pairing(
        &self,
        socket: TcpStream,
    ) -> io::Result<(String, StreamOwned<ClientConnection, TcpStream>)> {
        self.connect_with_pins(socket, None)
    }

    fn connect_with_pins(
        &self,
        mut socket: TcpStream,
        pins: Option<Vec<String>>,
    ) -> io::Result<(String, StreamOwned<ClientConnection, TcpStream>)> {
        let mut cfg =
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(tls_error)?
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(PeerProof(pins)))
                .with_client_auth_cert(self.chain(), self.key())
                .map_err(tls_error)?;
        cfg.alpn_protocols = vec![ALPN.to_vec()];
        cfg.resumption = rustls::client::Resumption::disabled();
        let mut conn = ClientConnection::new(
            Arc::new(cfg),
            ServerName::try_from("xlink.invalid").unwrap(),
        )
        .map_err(tls_error)?;
        conn.complete_io(&mut socket)?;
        if conn.alpn_protocol() != Some(ALPN) {
            return Err(invalid());
        }
        let cert = conn
            .peer_certificates()
            .and_then(|certs| certs.first())
            .ok_or_else(invalid)?;
        let pin = fingerprint(cert.as_ref()).map_err(tls_error)?;
        Ok((pin, StreamOwned::new(conn, socket)))
    }
}

pub(super) fn accept(
    cfg: Arc<ServerConfig>,
    mut socket: TcpStream,
) -> io::Result<(String, StreamOwned<ServerConnection, TcpStream>)> {
    let mut conn = ServerConnection::new(cfg).map_err(tls_error)?;
    conn.complete_io(&mut socket)?;
    if conn.alpn_protocol() != Some(ALPN) {
        return Err(invalid());
    }
    let cert = conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .ok_or_else(invalid)?;
    let id = fingerprint(cert.as_ref()).map_err(tls_error)?;
    Ok((id, StreamOwned::new(conn, socket)))
}

// TLS proves key possession. Only short-code pairing may defer trust to PAKE.
#[derive(Debug)]
struct PeerProof(Option<Vec<String>>);
impl ServerCertVerifier for PeerProof {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if leaf.len() > 4096 || !chain.is_empty() {
            return Err(Error::General("invalid device certificate".into()));
        }
        let pin = fingerprint(leaf.as_ref())?;
        if self.0.as_ref().is_some_and(|pins| !pins.contains(&pin)) {
            return Err(Error::General("device fingerprint mismatch".into()));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 required".into()))
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            signature,
            &rustls::crypto::ring::default_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}
impl ClientCertVerifier for PeerProof {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        if leaf.len() > 4096 || !chain.is_empty() {
            return Err(Error::General("invalid device certificate".into()));
        }
        fingerprint(leaf.as_ref())?;
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        ServerCertVerifier::verify_tls12_signature(self, m, c, s)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        ServerCertVerifier::verify_tls13_signature(self, m, c, s)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ServerCertVerifier::supported_verify_schemes(self)
    }
}

fn tls_error(_: Error) -> io::Error {
    io::Error::other("设备 TLS 验证失败")
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "无效的传输协议数据")
}
pub(super) fn read<T: DeserializeOwned>(reader: &mut impl Read) -> io::Result<T> {
    let mut length = [0; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_FRAME {
        return Err(invalid());
    }
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload)?;
    serde_json::from_slice(&payload).map_err(|_| invalid())
}
pub(super) fn write(writer: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|_| invalid())?;
    if bytes.len() > MAX_FRAME {
        return Err(invalid());
    }
    writer.write_all(&(bytes.len() as u32).to_be_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct File {
    pub(super) name: String,
    pub(super) size: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "op")]
pub(super) enum Request {
    Pair { secret: [u8; 32] },
    PairPin { point: Vec<u8> },
    Probe,
    Offer { id: String, files: Vec<File> },
    Receipt { id: String },
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "result")]
pub(super) enum Reply {
    Ok,
    /// 设备名（电脑真名）。**只走已认证通道**：UDP 发现按约定不带姓名，
    /// 所以名字只能从探测回应里拿。新版本对端在探测回应之后补发这一条；
    /// 旧版本不会发，收到方按指纹名显示。
    Hello {
        name: String,
    },
    PairPoint {
        point: Vec<u8>,
        proof: Vec<u8>,
    },
    Denied,
    Busy,
    Expired,
    Rejected,
    Storage,
    /// 已配对名额满（对端不能再登记新设备）。**要和 Storage 分开**：存储失败让用户
    /// 去查数据目录，名额满要让他去对端删掉一台设备。
    Limit,
    /// 摘要不符：收到的文件与发送端算出的对不上（传输中损坏）。
    /// **要和 Storage 分开**：这不是磁盘问题，要做的是重发这个文件。
    Corrupt,
    Receipt {
        confirmed: Vec<usize>,
        complete: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    #[test]
    fn ticket_requires_the_pinned_server_and_proves_the_client_key() {
        let server = Identity::new().unwrap();
        let client = Identity::new().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let cfg = server.server().unwrap();
        let client_id = client.id().unwrap();
        let worker = std::thread::spawn(move || {
            assert!(accept(cfg.clone(), listener.accept().unwrap().0).is_err());
            let (pin, mut stream) = accept(cfg, listener.accept().unwrap().0).unwrap();
            assert_eq!(pin, client_id);
            assert!(matches!(read(&mut stream).unwrap(), Request::Probe));
            write(&mut stream, &Reply::Ok).unwrap();
        });
        assert!(client
            .connect(TcpStream::connect(address).unwrap(), &client.id().unwrap())
            .is_err());
        let mut stream = client
            .connect(TcpStream::connect(address).unwrap(), &server.id().unwrap())
            .unwrap();
        write(&mut stream, &Request::Probe).unwrap();
        assert!(matches!(read(&mut stream).unwrap(), Reply::Ok));
        worker.join().unwrap();
    }
    #[test]
    fn frame_bound_rejects_length_before_reading() {
        let length = (MAX_FRAME as u32 + 1).to_be_bytes();
        assert_eq!(
            read::<Request>(&mut length.as_slice())
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
}
