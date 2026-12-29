//! rustls setup, pinned peer certificate verification, and TLS configuration builders.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;
use std::sync::{Arc, RwLock};

use crate::util::read_unpoisoned;

use rustls::client::ResolvesClientCert;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error as TlsError,
    ServerConfig, SignatureScheme,
};

// rustls 0.23.48+ deprecates its ring provider in favor of aws-lc-rs; this crate selects
// the ring feature, so the deprecated provider remains the required implementation.
#[allow(deprecated)]
pub fn ring_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub fn load_certs_pem(path: &Path) -> io::Result<Vec<CertificateDer<'static>>> {
    let f = File::open(path)?;
    let mut reader = BufReader::new(f);
    let certs: Result<Vec<_>, _> = rustls_pemfile::certs(&mut reader).collect();
    let certs = certs?;
    if certs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("no certificates found in {}", path.display()),
        ));
    }
    Ok(certs)
}

pub fn load_private_key_pem(path: &Path) -> io::Result<PrivateKeyDer<'static>> {
    let f = File::open(path)?;
    let mut reader = BufReader::new(f);
    rustls_pemfile::private_key(&mut reader)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("no private key found in {}", path.display()),
        )
    })
}

pub fn load_certified_key(
    cert_path: &Path,
    key_path: &Path,
    provider: &CryptoProvider,
) -> io::Result<Arc<CertifiedKey>> {
    let certs = load_certs_pem(cert_path)?;
    let key_der = load_private_key_pem(key_path)?;
    let signing_key = provider
        .key_provider
        .load_private_key(key_der)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    Ok(Arc::new(CertifiedKey::new(certs, signing_key)))
}

#[derive(Clone)]
pub struct TlsTrustState {
    pub identity: Arc<CertifiedKey>,
    /// Map from peer_id -> list of pinned out-of-band leaf certificate DERs.
    pub peer_certs: BTreeMap<String, Vec<Vec<u8>>>,
}

impl TlsTrustState {
    /// Identify an authenticated peer by exact leaf certificate DER match.
    /// Returns None if unknown or ambiguous across multiple peers.
    pub fn identify_peer(&self, leaf_der: &[u8]) -> Option<String> {
        let mut matched: Option<&str> = None;
        for (peer_id, certs) in &self.peer_certs {
            if certs.iter().any(|c| c.as_slice() == leaf_der) {
                if matched.is_some() {
                    // Ambiguous shared certificate across two peer IDs is forbidden.
                    return None;
                }
                matched = Some(peer_id.as_str());
            }
        }
        matched.map(str::to_string)
    }

    pub fn peer_allows_cert(&self, peer_id: &str, leaf_der: &[u8]) -> bool {
        self.peer_certs
            .get(peer_id)
            .is_some_and(|certs| certs.iter().any(|c| c.as_slice() == leaf_der))
    }
}

struct DynamicIdentityResolver {
    state: Arc<RwLock<TlsTrustState>>,
}

impl fmt::Debug for DynamicIdentityResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DynamicIdentityResolver")
    }
}

impl ResolvesServerCert for DynamicIdentityResolver {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(read_unpoisoned(&self.state).identity.clone())
    }
}

impl ResolvesClientCert for DynamicIdentityResolver {
    fn resolve(
        &self,
        _root_hint_subjects: &[&[u8]],
        _sigschemes: &[SignatureScheme],
    ) -> Option<Arc<CertifiedKey>> {
        Some(read_unpoisoned(&self.state).identity.clone())
    }

    fn has_certs(&self) -> bool {
        true
    }
}

struct PinnedClientVerifier {
    state: Arc<RwLock<TlsTrustState>>,
    provider: Arc<CryptoProvider>,
}

impl fmt::Debug for PinnedClientVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PinnedClientVerifier")
    }
}

impl ClientCertVerifier for PinnedClientVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, TlsError> {
        let guard = read_unpoisoned(&self.state);
        if guard.identify_peer(end_entity.as_ref()).is_some() {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(TlsError::InvalidCertificate(CertificateError::UnknownIssuer))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

struct PinnedServerVerifier {
    expected_peer_id: String,
    state: Arc<RwLock<TlsTrustState>>,
    provider: Arc<CryptoProvider>,
}

impl fmt::Debug for PinnedServerVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PinnedServerVerifier")
            .field("expected_peer_id", &self.expected_peer_id)
            .finish()
    }
}

impl ServerCertVerifier for PinnedServerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let guard = read_unpoisoned(&self.state);
        if guard.peer_allows_cert(&self.expected_peer_id, end_entity.as_ref()) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(TlsError::InvalidCertificate(CertificateError::UnknownIssuer))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

pub fn build_server_config(
    provider: Arc<CryptoProvider>,
    state: Arc<RwLock<TlsTrustState>>,
) -> io::Result<Arc<ServerConfig>> {
    let verifier =
        Arc::new(PinnedClientVerifier { state: state.clone(), provider: provider.clone() });
    let resolver = Arc::new(DynamicIdentityResolver { state });
    let cfg = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| io::Error::other(e.to_string()))?
        .with_client_cert_verifier(verifier)
        .with_cert_resolver(resolver);
    Ok(Arc::new(cfg))
}

pub fn build_client_config(
    provider: Arc<CryptoProvider>,
    state: Arc<RwLock<TlsTrustState>>,
    expected_peer_id: &str,
) -> io::Result<Arc<ClientConfig>> {
    let verifier = Arc::new(PinnedServerVerifier {
        expected_peer_id: expected_peer_id.to_string(),
        state: state.clone(),
        provider: provider.clone(),
    });
    let resolver = Arc::new(DynamicIdentityResolver { state });
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| io::Error::other(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_cert_resolver(resolver);
    Ok(Arc::new(cfg))
}
