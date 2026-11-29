//! UKEY2 key agreement and the SecureMessage layer of Quick Share.
//!
//! P-256 ECDH, HKDF/HMAC-SHA256 and SHA-2 come from `ring` (already linked for the update
//! check's TLS); AES-256-CBC uses the small RustCrypto `aes` block cipher. The key schedule
//! follows Google's UKEY2 README and Chromium's `d2d_crypto_ops.cc`, as documented by
//! NearDrop's PROTOCOL.md.

use crate::Error;
use crate::proto;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray};
use ring::rand::{SecureRandom, SystemRandom};
use ring::{agreement, digest, hkdf, hmac};

/// `SHA256("D2D")`: salt for the device-to-device keys.
pub const D2D_SALT: [u8; 32] = [
    0x82, 0xAA, 0x55, 0xA0, 0xD3, 0x97, 0xF8, 0x83, 0x46, 0xCA, 0x1C, 0xEE, 0x8D, 0x39, 0x09, 0xB9,
    0x5F, 0x13, 0xFA, 0x7D, 0xEB, 0x1D, 0x4A, 0xB3, 0x83, 0x76, 0xB8, 0x25, 0x6D, 0xA8, 0x55, 0x10,
];

/// `SHA256("SecureMessage")`: salt for the encryption and signing keys.
pub const SECURE_MESSAGE_SALT: [u8; 32] = [
    0xBF, 0x9D, 0x2A, 0x53, 0xC6, 0x36, 0x16, 0xD7, 0x5D, 0xB0, 0xA7, 0x16, 0x5B, 0x91, 0xC1, 0xEF,
    0x73, 0xE5, 0x37, 0xF2, 0x42, 0x74, 0x05, 0xFA, 0x23, 0x61, 0x0A, 0x4B, 0xE6, 0x57, 0x64, 0x2E,
];

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    SystemRandom::new()
        .fill(&mut out)
        .expect("the OS random number generator failed");
    out
}

pub fn random_i64() -> i64 {
    i64::from_le_bytes(random_bytes())
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(digest::digest(&digest::SHA256, data).as_ref());
    out
}

pub fn sha512(data: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA512, data).as_ref().to_vec()
}

struct Len(usize);

impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

/// HKDF-SHA256 (RFC 5869) with a 32-byte output.
pub fn hkdf_sha256(ikm: &[u8], salt: &[u8], info: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt)
        .extract(ikm)
        .expand(&[info], Len(32))
        .and_then(|okm| okm.fill(&mut out))
        .expect("32 bytes is a valid HKDF-SHA256 length");
    out
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data)
        .as_ref()
        .to_vec()
}

/// The 4-digit code both screens show (Chromium's `nearby_sharing_service_impl.cc`): a
/// rolling hash of the UKEY2 auth string read as signed bytes.
pub fn pin_code(auth: &[u8]) -> String {
    const MODULO: i64 = 9973;
    let (mut hash, mut multiplier) = (0i64, 1i64);
    for &b in auth {
        hash = (hash + i64::from(b as i8) * multiplier) % MODULO;
        multiplier = (multiplier * 31) % MODULO;
    }
    format!("{:04}", hash.abs())
}

// ----- AES-256-CBC with PKCS#7 padding ----------------------------------------------------

pub fn aes_cbc_encrypt(key: &[u8; 32], iv: &[u8; 16], plain: &[u8]) -> Vec<u8> {
    let cipher = aes::Aes256::new(GenericArray::from_slice(key));
    let pad = 16 - plain.len() % 16;
    let mut data = Vec::with_capacity(plain.len() + pad);
    data.extend_from_slice(plain);
    data.resize(plain.len() + pad, pad as u8);
    let mut prev = *iv;
    for block in data.as_chunks_mut::<16>().0 {
        for (b, p) in block.iter_mut().zip(prev) {
            *b ^= p;
        }
        cipher.encrypt_block(GenericArray::from_mut_slice(block));
        prev.copy_from_slice(block);
    }
    data
}

pub fn aes_cbc_decrypt(key: &[u8; 32], iv: &[u8], data: &[u8]) -> Result<Vec<u8>, Error> {
    if iv.len() != 16 || data.is_empty() || !data.len().is_multiple_of(16) {
        return Err(Error::Protocol("bad AES-CBC message length"));
    }
    let cipher = aes::Aes256::new(GenericArray::from_slice(key));
    let mut out = data.to_vec();
    let mut prev = [0u8; 16];
    prev.copy_from_slice(iv);
    for block in out.as_chunks_mut::<16>().0 {
        let mut this = [0u8; 16];
        this.copy_from_slice(&block[..]);
        cipher.decrypt_block(GenericArray::from_mut_slice(block));
        for (b, p) in block.iter_mut().zip(prev) {
            *b ^= p;
        }
        prev = this;
    }
    let pad = usize::from(*out.last().unwrap_or(&0));
    if pad == 0
        || pad > 16
        || out[out.len() - pad..]
            .iter()
            .any(|&b| usize::from(b) != pad)
    {
        return Err(Error::Protocol("bad AES-CBC padding"));
    }
    out.truncate(out.len() - pad);
    Ok(out)
}

// ----- UKEY2 -------------------------------------------------------------------------------

/// An ephemeral P-256 key pair for one connection.
pub struct KeyPair {
    private: agreement::EphemeralPrivateKey,
    /// Uncompressed SEC1 point: `04 || x || y`.
    public: Vec<u8>,
}

impl KeyPair {
    pub fn generate() -> Self {
        let rng = SystemRandom::new();
        let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng)
            .expect("P-256 key generation failed");
        let public = private
            .compute_public_key()
            .expect("P-256 public key")
            .as_ref()
            .to_vec();
        Self { private, public }
    }

    /// Serialized `GenericPublicKey` for UKEY2 messages.
    pub fn generic_public_key(&self) -> Vec<u8> {
        proto::encode_p256_key(&self.public[1..33], &self.public[33..65])
    }

    /// `SHA256(x of the ECDH shared point)`: UKEY2's derived secret.
    pub fn agree(self, peer_generic_key: &[u8]) -> Result<[u8; 32], Error> {
        let (x, y) = proto::decode_p256_key(peer_generic_key)?;
        let mut point = Vec::with_capacity(65);
        point.push(4);
        point.extend_from_slice(&x);
        point.extend_from_slice(&y);
        let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, point);
        agreement::agree_ephemeral(self.private, &peer, sha256)
            .map_err(|_| Error::Protocol("invalid peer public key"))
    }
}

/// Everything UKEY2 yields for one connection, already oriented for this side.
pub struct SessionKeys {
    pub pin: String,
    pub send: SendKeys,
    pub recv: RecvKeys,
}

pub struct SendKeys {
    encrypt: [u8; 32],
    hmac: [u8; 32],
    seq: i32,
}

pub struct RecvKeys {
    decrypt: [u8; 32],
    hmac: [u8; 32],
    seq: i32,
}

/// Derives the PIN and the SecureMessage keys from UKEY2's derived secret and the raw
/// ClientInit and ServerInit messages (`Ukey2Message` bytes without length prefix).
pub fn derive_keys(
    derived_secret: &[u8; 32],
    client_init: &[u8],
    server_init: &[u8],
    is_server: bool,
) -> SessionKeys {
    let mut info = Vec::with_capacity(client_init.len() + server_init.len());
    info.extend_from_slice(client_init);
    info.extend_from_slice(server_init);
    let auth = hkdf_sha256(derived_secret, b"UKEY2 v1 auth", &info);
    let next = hkdf_sha256(derived_secret, b"UKEY2 v1 next", &info);
    let d2d_client = hkdf_sha256(&next, &D2D_SALT, b"client");
    let d2d_server = hkdf_sha256(&next, &D2D_SALT, b"server");
    let client_enc = hkdf_sha256(&d2d_client, &SECURE_MESSAGE_SALT, b"ENC:2");
    let client_sig = hkdf_sha256(&d2d_client, &SECURE_MESSAGE_SALT, b"SIG:1");
    let server_enc = hkdf_sha256(&d2d_server, &SECURE_MESSAGE_SALT, b"ENC:2");
    let server_sig = hkdf_sha256(&d2d_server, &SECURE_MESSAGE_SALT, b"SIG:1");
    let (send, recv) = if is_server {
        ((server_enc, server_sig), (client_enc, client_sig))
    } else {
        ((client_enc, client_sig), (server_enc, server_sig))
    };
    SessionKeys {
        pin: pin_code(&auth),
        send: SendKeys {
            encrypt: send.0,
            hmac: send.1,
            seq: 0,
        },
        recv: RecvKeys {
            decrypt: recv.0,
            hmac: recv.1,
            seq: 0,
        },
    }
}

impl SendKeys {
    /// Wraps a serialized `OfflineFrame` into a signed, encrypted `SecureMessage`.
    pub fn seal(&mut self, frame: &[u8]) -> Vec<u8> {
        self.seq = self.seq.wrapping_add(1);
        let plain = proto::encode_d2d(frame, self.seq);
        let iv: [u8; 16] = random_bytes();
        self.seal_with_iv(&plain, &iv)
    }

    fn seal_with_iv(&self, plain: &[u8], iv: &[u8; 16]) -> Vec<u8> {
        let body = aes_cbc_encrypt(&self.encrypt, iv, plain);
        let header_and_body = proto::encode_header_and_body(iv, &body);
        let signature = hmac_sha256(&self.hmac, &header_and_body);
        proto::encode_secure_message(&header_and_body, &signature)
    }
}

impl RecvKeys {
    /// Checks the signature and sequence number of a `SecureMessage` and returns the
    /// serialized `OfflineFrame` inside.
    pub fn open(&mut self, secure_message: &[u8]) -> Result<Vec<u8>, Error> {
        let (header_and_body, signature) = proto::decode_secure_message(secure_message)?;
        hmac::verify(
            &hmac::Key::new(hmac::HMAC_SHA256, &self.hmac),
            header_and_body,
            signature,
        )
        .map_err(|_| Error::Protocol("message signature mismatch"))?;
        let (iv, body) = proto::decode_header_and_body(header_and_body)?;
        let plain = aes_cbc_decrypt(&self.decrypt, &iv, body)?;
        let (frame, seq) = proto::decode_d2d(&plain)?;
        self.seq = self.seq.wrapping_add(1);
        if seq != self.seq {
            return Err(Error::Protocol("unexpected message sequence number"));
        }
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn salts_are_the_documented_hashes() {
        assert_eq!(sha256(b"D2D"), D2D_SALT);
        assert_eq!(sha256(b"SecureMessage"), SECURE_MESSAGE_SALT);
        // The mDNS service type is the start of SHA256("NearbySharing").
        assert_eq!(&sha256(b"NearbySharing")[..6], hex("FC9F5ED42C8A"));
    }

    #[test]
    fn hkdf_matches_rfc5869_test_case_1() {
        let ikm = [0x0b; 22];
        let salt = hex("000102030405060708090a0b0c");
        let info = hex("f0f1f2f3f4f5f6f7f8f9");
        let okm = hex(
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865",
        );
        assert_eq!(hkdf_sha256(&ikm, &salt, &info), okm[..32]);
    }

    #[test]
    fn hmac_matches_rfc4231_test_case_2() {
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            mac,
            hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")
        );
    }

    #[test]
    fn aes_cbc_matches_nist_sp800_38a() {
        // F.2.5 CBC-AES256.Encrypt, first two blocks.
        let key: [u8; 32] = hex("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4")
            .try_into()
            .unwrap();
        let iv: [u8; 16] = hex("000102030405060708090a0b0c0d0e0f").try_into().unwrap();
        let plain = hex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51");
        let cipher = aes_cbc_encrypt(&key, &iv, &plain);
        assert_eq!(
            cipher[..32],
            hex("f58c4c04d6e5f1ba779eabfb5f7bfbd69cfc4e967edb808d679f777bc6702c7d")
        );
        // The third block is the PKCS#7 padding (16 × 0x10).
        assert_eq!(cipher.len(), 48);
        assert_eq!(aes_cbc_decrypt(&key, &iv, &cipher).unwrap(), plain);
        for len in [0, 1, 15, 16, 17, 100] {
            let msg = vec![7u8; len];
            let c = aes_cbc_encrypt(&key, &iv, &msg);
            assert_eq!(aes_cbc_decrypt(&key, &iv, &c).unwrap(), msg);
        }
    }

    #[test]
    fn bad_padding_is_rejected() {
        let key = [1u8; 32];
        let iv = [2u8; 16];
        let mut c = aes_cbc_encrypt(&key, &iv, b"hello");
        let n = c.len();
        c[n - 1] ^= 0x55;
        assert!(aes_cbc_decrypt(&key, &iv, &c).is_err());
        assert!(aes_cbc_decrypt(&key, &iv, &c[..15]).is_err());
    }

    /// Reference values computed independently with Python's `hmac`/`hashlib`
    /// (see docs/research/nearby-share.md, "Test vectors").
    #[test]
    fn key_schedule_matches_reference_vectors() {
        let secret: [u8; 32] = std::array::from_fn(|i| i as u8);
        let client_init = b"client-init-bytes";
        let server_init = b"server-init-bytes";
        let server = derive_keys(&secret, client_init, server_init, true);
        let server_enc = hex("c979054b5e9c57938846977e49f651218caaf2add8d589ac7c58d4414d965caf");
        let server_sig = hex("36776629a334929ba6b8b40a2b99799cf4db6c740fc62e942d69779a85dde0c1");
        let client_enc = hex("09fbf300bebdb5f73424184fcec33831447c7985558e9b766f7514cd00173246");
        let client_sig = hex("d7970f094bd357e312089febae2a5da2483557a7be2aa8d3ae98c51cd012af2d");
        assert_eq!(server.pin, "1670");
        assert_eq!(server.send.encrypt.to_vec(), server_enc);
        assert_eq!(server.send.hmac.to_vec(), server_sig);
        assert_eq!(server.recv.decrypt.to_vec(), client_enc);
        assert_eq!(server.recv.hmac.to_vec(), client_sig);
        let client = derive_keys(&secret, client_init, server_init, false);
        assert_eq!(client.pin, "1670");
        assert_eq!(client.send.encrypt.to_vec(), client_enc);
        assert_eq!(client.recv.hmac.to_vec(), server_sig);
    }

    #[test]
    fn pin_uses_signed_bytes() {
        assert_eq!(pin_code(&[]), "0000");
        assert_eq!(pin_code(&[1]), "0001");
        // -1 * 1 + 2 * 31 = 61
        assert_eq!(pin_code(&[0xff, 2]), "0061");
        // A negative total prints its absolute value.
        assert_eq!(pin_code(&[0x80]), "0128");
    }

    #[test]
    fn ecdh_agrees_and_secure_messages_round_trip() {
        let (a, b) = (KeyPair::generate(), KeyPair::generate());
        let (a_pub, b_pub) = (a.generic_public_key(), b.generic_public_key());
        let sa = a.agree(&b_pub).unwrap();
        let sb = b.agree(&a_pub).unwrap();
        assert_eq!(sa, sb);
        let mut client = derive_keys(&sa, b"ci", b"si", false);
        let mut server = derive_keys(&sb, b"ci", b"si", true);
        assert_eq!(client.pin, server.pin);
        for i in 0..3u8 {
            let sealed = client.send.seal(&[i; 40]);
            assert_eq!(server.recv.open(&sealed).unwrap(), [i; 40]);
            let sealed = server.send.seal(&[i]);
            assert_eq!(client.recv.open(&sealed).unwrap(), [i]);
        }
        // Replays and tampering are refused.
        let sealed = client.send.seal(b"x");
        let mut tampered = sealed.clone();
        let n = tampered.len();
        tampered[n - 1] ^= 1;
        assert!(server.recv.open(&tampered).is_err());
        assert!(server.recv.open(&sealed).is_ok());
        assert!(server.recv.open(&sealed).is_err());
    }

    #[test]
    fn invalid_peer_keys_are_refused() {
        let a = KeyPair::generate();
        let bogus = proto::encode_p256_key(&[1; 32], &[2; 32]);
        assert!(a.agree(&bogus).is_err());
    }
}
