//! TLS settings shared by the server's outgoing connections.

use anyhow::Result;

/// A client configuration that trusts the system's certificates.
pub(crate) fn client_config() -> Result<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    #[allow(unused_mut)]
    let mut certificates = rustls_native_certs::load_native_certs();
    // Only Termux's bundle is searched on Android, which apps cannot use.
    #[cfg(target_os = "android")]
    if certificates.certs.is_empty() {
        certificates = rustls_native_certs::load_certs_from_paths(
            None,
            Some(std::path::Path::new("/system/etc/security/cacerts")),
        );
    }
    roots.add_parsable_certificates(certificates.certs);
    // The ring provider builds on the server's Unix and Android targets.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    Ok(rustls::ClientConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth())
}
