//! The shared client builder's TLS floor and verification, and the fixture
//! the per-client checks rely on (ADR-0172, CASA 4.1.1 and 4.1.2).

use std::time::Duration;

use super::*;
use crate::test_support::{
    UntrustedTlsServer, assert_offers_tls_1_2_or_later, assert_refuses_untrusted_certificate,
    offered_versions, untrusted_cert_pem,
};

/// The builder carries TLS 1.2 as its minimum. reqwest shows the setting
/// only when one is made, so this fails if the floor is removed.
#[test]
fn the_builder_sets_tls_1_2_as_the_minimum() {
    assert_eq!(MIN_TLS_VERSION, Version::TLS_1_2);
    let debug = format!("{:?}", builder());
    assert!(
        debug.contains(&format!("tls_version_min: {MIN_TLS_VERSION:?}")),
        "{debug}"
    );
    // Verification is on: reqwest names these fields only when it is off.
    assert!(!debug.contains("danger"), "{debug}");
}

/// A client from the builder refuses a self-signed certificate and offers
/// TLS 1.2 or later only.
#[test]
fn a_builder_client_refuses_a_self_signed_certificate() {
    assert_refuses_untrusted_certificate(|| builder().build());
}

/// The fixture is a working TLS server: a client that trusts its certificate
/// gets the reply, so the other tests' refusals come from trust alone, not
/// from a broken fixture or a host name mismatch.
#[test]
fn a_client_that_trusts_the_fixture_gets_its_reply() {
    let server = UntrustedTlsServer::start();
    let certificate = reqwest::Certificate::from_pem(untrusted_cert_pem()).expect("fixture cert");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .expect("test runtime");
    let body = runtime.block_on(async {
        let client = builder()
            .no_proxy()
            .add_root_certificate(certificate)
            .build()
            .expect("client");
        let response =
            tokio::time::timeout(Duration::from_secs(15), client.get(server.url()).send())
                .await
                .expect("finished")
                .expect("the trusted fixture answers");
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        response.text().await.expect("body")
    });
    let record = server.finish();
    assert_eq!(body, "ok");
    assert_eq!(record.outcome, Ok(()));
    assert_offers_tls_1_2_or_later(&record.received);
}

/// A ClientHello record listing `versions` in `supported_versions`, with
/// one other extension before it.
fn client_hello(versions: &[u16]) -> Vec<u8> {
    let mut list = Vec::new();
    for version in versions {
        list.extend_from_slice(&version.to_be_bytes());
    }
    let mut supported = vec![u8::try_from(list.len()).expect("short list")];
    supported.extend_from_slice(&list);

    let mut extensions = Vec::new();
    // server_name, empty.
    extensions.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]);
    extensions.extend_from_slice(&0x002b_u16.to_be_bytes());
    extensions.extend_from_slice(&u16::try_from(supported.len()).expect("short").to_be_bytes());
    extensions.extend_from_slice(&supported);

    let mut hello = vec![0x03, 0x03];
    hello.extend_from_slice(&[0x11; 32]);
    // An empty session, one cipher suite, and null compression.
    hello.extend_from_slice(&[0x00, 0x00, 0x02, 0x13, 0x01, 0x01, 0x00]);
    hello.extend_from_slice(
        &u16::try_from(extensions.len())
            .expect("short")
            .to_be_bytes(),
    );
    hello.extend_from_slice(&extensions);

    let length = u32::try_from(hello.len()).expect("short").to_be_bytes();
    let mut handshake = vec![0x01];
    handshake.extend_from_slice(length.get(1..).expect("three bytes"));
    handshake.extend_from_slice(&hello);

    let mut record = vec![0x16, 0x03, 0x01];
    record.extend_from_slice(&u16::try_from(handshake.len()).expect("short").to_be_bytes());
    record.extend_from_slice(&handshake);
    record
}

/// The parser reads the offered versions and drops GREASE values.
#[test]
fn the_client_hello_parser_reads_the_offered_versions() {
    let bytes = client_hello(&[0x2a2a, 0x0304, 0x0303]);
    assert_eq!(offered_versions(&bytes), Some(vec![0x0304, 0x0303]));
    assert_offers_tls_1_2_or_later(&bytes);
    // A truncated record, or one that is not a handshake, holds no offer.
    let cut = bytes.get(..bytes.len() - 1).expect("shorter");
    assert_eq!(offered_versions(cut), None);
    let mut alert = bytes.clone();
    *alert.first_mut().expect("type") = 0x15;
    assert_eq!(offered_versions(&alert), None);
}

/// The check fails for a client that offers TLS 1.1, so it can catch a
/// client without the floor on a system whose policy allows TLS 1.1.
#[test]
#[should_panic(expected = "below TLS 1.2")]
fn the_version_check_fails_for_an_offer_of_tls_1_1() {
    assert_offers_tls_1_2_or_later(&client_hello(&[0x0304, 0x0303, 0x0302]));
}
