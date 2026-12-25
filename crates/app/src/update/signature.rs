//! The minisign signature of a release's checksum list. The list names every package with
//! its version, so a valid signature also rules out an older release's list.

use minisign_verify::{Error, PublicKey, Signature};

/// From `crates/app/update-key.pub` through `build.rs`; empty until a key is filled in.
pub const PUBLIC_KEY: &str = env!("SNAPTERN_UPDATE_KEY");

/// Checks that `signature` (a `.minisig` file) was made for `sums` with `key`.
pub fn verify(key: &str, sums: &[u8], signature: &[u8]) -> Result<(), &'static str> {
    let key = PublicKey::from_base64(key)
        .map_err(|_| "This build of Snaptern has no key to check updates with.")?;
    let signature = std::str::from_utf8(signature)
        .ok()
        .and_then(|s| Signature::decode(s).ok())
        .ok_or("The release's signature can't be read.")?;
    key.verify(sums, &signature, false).map_err(|e| match e {
        Error::UnexpectedKeyId | Error::UnexpectedAlgorithm => {
            "The release is signed with a different key."
        }
        _ => "The release's checksums don't match their signature.",
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use minisign::{KeyAlgorithm, KeyPair};

    /// A throwaway signing key.
    pub struct Key(KeyPair);

    impl Key {
        pub fn new() -> Self {
            Self(KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap())
        }

        pub fn public(&self) -> String {
            self.0.pk.to_base64()
        }

        pub fn sign(&self, text: &str) -> String {
            minisign::sign(None, &self.0.sk, text.as_bytes(), None, None)
                .unwrap()
                .to_string()
        }
    }

    /// Made with a throwaway key by the minisign 2.0.1 command line tool, which signs the
    /// releases.
    const CLI_KEY: &str = "RWSFAbTAskSdHyXqXisT1Ujw0idOBuxsdjJZNRO7xpb1UX6FOJPqCsAf";
    const CLI_SUMS: &str = "abc  Snaptern-1.0.0-x\n";
    const CLI_SIGNATURE: &str = "\
untrusted comment: signature from minisign secret key\n\
RUSFAbTAskSdHyxOE0r4KdDbsNg8Ocd2a2xx4kaDT/YQeFGnVq98i0gN/lc+RGzHMX/1Pc5C56ZL2x+0MAWhDzqJJ4N+h0eVdg0=\n\
trusted comment: timestamp:1798141822	file:sums	hashed\n\
CEHdnbMrGtS2Hv446cCBZEgizxOHR0Mp3lgS2fDv6/pKaQxASSBndAKBf7GVUILifhMZSZZpWcyIt3yhBHbvCg==";
    /// The same with `-l` (not hashed first).
    const CLI_LEGACY: &str = "\
untrusted comment: signature from minisign secret key\n\
RWSFAbTAskSdH5E4QCYim5zxlUD94inswdW21NCOEJSA7epSy7MIqU/1ny327o8T98znWL52Cnv244LP0sKzFQQ+0ZqtKGSKZAs=\n\
trusted comment: timestamp:1798141861	file:sums\n\
4qLDHObmr9M41HEDvln7Pw1S1eIAwbDNHa25RdHryBmA7cq+YT0yGUAUId2UH8Ne8zwAt6m0l8Z75iK0k02zAA==";

    #[test]
    fn accepts_the_command_line_tools_signature() {
        let check =
            |sums: &str, signature: &str| verify(CLI_KEY, sums.as_bytes(), signature.as_bytes());
        assert_eq!(check(CLI_SUMS, CLI_SIGNATURE), Ok(()));
        assert!(check("abd  Snaptern-1.0.0-x\n", CLI_SIGNATURE).is_err());
        assert!(check(CLI_SUMS, &CLI_SIGNATURE.replace("file:sums", "file:other")).is_err());
        assert!(check(CLI_SUMS, CLI_LEGACY).is_err());
    }

    #[test]
    fn refuses_unusable_keys_and_signatures() {
        let key = Key::new();
        let signature = key.sign("sums");
        assert_eq!(verify(&key.public(), b"sums", signature.as_bytes()), Ok(()));
        for bad in ["", "Not Found", &signature[..signature.len() / 2]] {
            assert_eq!(
                verify(&key.public(), b"sums", bad.as_bytes()),
                Err("The release's signature can't be read.")
            );
        }
        for no_key in ["", "NOT-SET"] {
            assert!(verify(no_key, b"sums", signature.as_bytes()).is_err());
        }
    }
}
