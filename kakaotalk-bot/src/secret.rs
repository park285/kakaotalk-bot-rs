use rustls::SupportedCipherSuite;
use rustls::crypto::aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256;
use zeroize::Zeroizing;

pub fn fingerprint(value: &[u8]) -> Zeroizing<[u8; 32]> {
    let provider = match TLS13_AES_128_GCM_SHA256 {
        SupportedCipherSuite::Tls13(suite) => suite.common.hash_provider,
        SupportedCipherSuite::Tls12(suite) => suite.common.hash_provider,
    };
    let mut digest = Zeroizing::new([0; 32]);
    digest.copy_from_slice(provider.hash(value).as_ref());
    digest
}
