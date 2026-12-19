pub(crate) fn builder() -> anyhow::Result<reqwest::ClientBuilder> {
    // Use only native roots so SSL_CERT_FILE and SSL_CERT_DIR can replace the system bundle.
    let mut roots = rustls::RootCertStore::empty();
    let (valid, invalid) =
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    anyhow::ensure!(
        valid != 0 || invalid == 0,
        "zero valid certificates found in native root store"
    );
    #[expect(deprecated, reason = "Retain the existing Ring TLS provider")]
    let provider = rustls::crypto::ring::default_provider();
    let mut tls = rustls::ClientConfig::builder_with_provider(provider.into())
        .with_protocol_versions(rustls::ALL_VERSIONS)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(reqwest::Client::builder().tls_backend_preconfigured(tls))
}
