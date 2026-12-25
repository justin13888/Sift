//! D-148: the value a sign-in can be bound to, so that whoever is between the two ends is found.

/// What ties a sign-in to this one TLS connection: RFC 9266's `tls-exporter` value (D-148).
///
/// `None` below TLS 1.3 and before the handshake is done. An older version's value is unique
/// only with an extension whose use rustls does not report, and a value that may not be unique
/// is one a caller must not claim. It is for **one** sign-in; the connection closes if that fails.
#[must_use]
pub fn channel_binding(session: &rustls::ClientConnection) -> Option<[u8; 32]> {
    if session.is_handshaking()
        || session.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3)
    {
        return None;
    }
    session
        .export_keying_material([0; 32], b"EXPORTER-Channel-Binding", Some(&[]))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::channel_binding;
    use crate::crypto_provider;
    use crate::tests::Unproven;
    use std::sync::Arc;

    /// A verifier that agrees to anything, so that a handshake with [`Unproven`] can finish.
    #[derive(Debug)]
    struct Agreeable;

    impl rustls::client::danger::ServerCertVerifier for Agreeable {
        fn verify_server_cert(
            &self,
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &[rustls::pki_types::CertificateDer<'_>],
            _: &rustls::pki_types::ServerName<'_>,
            _: &[u8],
            _: rustls::pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &rustls::pki_types::CertificateDer<'_>,
            dss: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            self.verify_tls12_signature(message, cert, dss)
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            vec![rustls::SignatureScheme::ECDSA_NISTP256_SHA256]
        }
    }

    /// Finish a handshake in memory at `version`: the client's end, what it binds to before and
    /// after, and what the server's end exports for the same label.
    fn bound(
        version: &'static rustls::SupportedProtocolVersion,
    ) -> (Option<[u8; 32]>, Option<[u8; 32]>, [u8; 32]) {
        let provider = Arc::new(crypto_provider());
        let server = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_protocol_versions(&[version])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Unproven));
        let client = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[version])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Agreeable))
            .with_no_client_auth();
        let mut server = rustls::ServerConnection::new(Arc::new(server)).unwrap();
        let mut client =
            rustls::ClientConnection::new(Arc::new(client), "example.com".try_into().unwrap())
                .unwrap();
        let before = channel_binding(&client);
        while client.is_handshaking() || server.is_handshaking() {
            let mut wire = Vec::new();
            while client.wants_write() {
                client.write_tls(&mut wire).unwrap();
            }
            server.read_tls(&mut wire.as_slice()).unwrap();
            server.process_new_packets().unwrap();
            let mut wire = Vec::new();
            while server.wants_write() {
                server.write_tls(&mut wire).unwrap();
            }
            client.read_tls(&mut wire.as_slice()).unwrap();
            client.process_new_packets().unwrap();
        }
        let theirs = server
            .export_keying_material([0; 32], b"EXPORTER-Channel-Binding", Some(&[]))
            .unwrap();
        (before, channel_binding(&client), theirs)
    }

    #[test]
    fn both_ends_of_a_tls_1_3_connection_bind_to_the_same_value_and_no_other_does() {
        // D-148: RFC 9266's value, on whichever provider this platform has.
        let (before, ours, theirs) = bound(&rustls::version::TLS13);
        assert_eq!(before, None, "bound to a connection that was not made yet");
        assert_eq!(ours, Some(theirs));
        assert_ne!(ours, bound(&rustls::version::TLS13).1);
    }

    #[test]
    fn an_older_connection_offers_nothing_to_bind_to() {
        // D-148: said to be unavailable rather than supplied from a value that may not be unique.
        let (_, ours, _) = bound(&rustls::version::TLS12);
        assert_eq!(ours, None);
    }
}
