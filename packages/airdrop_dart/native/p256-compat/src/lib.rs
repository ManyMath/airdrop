//! Compatibility facade exposing the P-256 0.14 implementation through the
//! small 0.13 API surface used by `owly-airdrop` 0.1.

pub use p256_v14::{FieldBytes, NistP256, Sec1Point};

pub mod pkcs8 {
    pub use p256_v14::pkcs8::*;
}

pub mod ecdsa {
    pub use p256_v14::ecdsa::{signature, Signature};

    use p256_v14::pkcs8::{EncodePrivateKey, SecretDocument};

    /// Compatibility wrapper restoring the 0.13 method names used upstream.
    pub struct SigningKey(p256_v14::ecdsa::SigningKey);

    impl SigningKey {
        pub fn from_bytes(bytes: &p256_v14::FieldBytes) -> Result<Self, signature::Error> {
            p256_v14::ecdsa::SigningKey::from_bytes(bytes).map(Self)
        }

        pub fn verifying_key(&self) -> VerifyingKey {
            VerifyingKey(*self.0.verifying_key())
        }
    }

    impl signature::Signer<Signature> for SigningKey {
        fn try_sign(&self, message: &[u8]) -> Result<Signature, signature::Error> {
            signature::Signer::try_sign(&self.0, message)
        }
    }

    impl EncodePrivateKey for SigningKey {
        fn to_pkcs8_der(&self) -> p256_v14::pkcs8::Result<SecretDocument> {
            self.0.to_pkcs8_der()
        }
    }

    pub struct VerifyingKey(p256_v14::ecdsa::VerifyingKey);

    impl VerifyingKey {
        pub fn to_encoded_point(&self, compress: bool) -> p256_v14::Sec1Point {
            self.0.to_sec1_point(compress)
        }
    }
}
