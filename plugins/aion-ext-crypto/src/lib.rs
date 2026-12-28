use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use aion_ext::{ExtManifest, ExtPlugin, ExtRuntimeError, ExtValue};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use pbkdf2::pbkdf2_hmac;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

const MANIFEST_JSON: &str = include_str!("../../../manifests/aion-crypto-1.0.0.json");
const AES_256_KEY_LEN: usize = 32;
const GCM_NONCE_LEN: usize = 12;
const GCM_TAG_LEN: usize = 16;
const MAX_RANDOM_BYTES: usize = 16 * 1024 * 1024;
const MAX_DERIVED_KEY_LEN: usize = 4096;

type HmacSha256 = Hmac<Sha256>;

/// `ExtPlugin` implementation for `aion/crypto@1.0.0`
/// (HMAC-SHA256, SHA-256, PBKDF2-SHA256, AES-256-GCM, OS CSPRNG random bytes).
pub struct CryptoPlugin {
    manifest: ExtManifest,
}

impl CryptoPlugin {
    pub fn new() -> Self {
        let manifest =
            ExtManifest::from_json_str(MANIFEST_JSON).expect("embedded crypto manifest is valid");
        Self { manifest }
    }

    fn compute_hmac_bytes(data: &str, secret: &str) -> Result<Vec<u8>, String> {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(secret.as_bytes())
            .map_err(|_| "invalid_key".to_string())?;
        mac.update(data.as_bytes());
        Ok(mac.finalize().into_bytes().to_vec())
    }

    fn to_hex(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    fn verify_hmac(
        data: &str,
        secret: &str,
        signature: &str,
        encoding: &str,
    ) -> Result<bool, String> {
        let expected_bytes = Self::compute_hmac_bytes(data, secret)?;
        let expected_str = match encoding.to_ascii_lowercase().as_str() {
            "hex" => Self::to_hex(&expected_bytes),
            "base64" | "b64" => base64::engine::general_purpose::STANDARD.encode(&expected_bytes),
            _ => return Err("invalid_encoding".to_string()),
        };

        let provided = if encoding.eq_ignore_ascii_case("hex") {
            signature.trim().to_ascii_lowercase()
        } else {
            signature.trim().to_string()
        };

        let eq = expected_str.as_bytes().ct_eq(provided.as_bytes());
        Ok(bool::from(eq))
    }

    /// Derives a key with PBKDF2-HMAC-SHA256, byte-for-byte compatible with
    /// Go's `pbkdf2.Key([]byte(secret), salt, iterations, keyLen, sha256.New)`.
    pub fn derive_key_pbkdf2_sha256(
        secret: &str,
        salt: &[u8],
        iterations: u32,
        key_len: usize,
    ) -> Result<Vec<u8>, String> {
        if iterations == 0 || key_len == 0 || key_len > MAX_DERIVED_KEY_LEN {
            return Err("invalid_input".to_string());
        }
        let mut derived = vec![0u8; key_len];
        pbkdf2_hmac::<Sha256>(secret.as_bytes(), salt, iterations, &mut derived);
        Ok(derived)
    }

    /// Encrypts UTF-8 plaintext using AES-256-GCM with a 12-byte OS CSPRNG nonce.
    /// Output format: `Base64Std(nonce_12 || ciphertext || tag_16)` (no prefix/wrapper).
    pub fn encrypt_aes_256_gcm(plaintext: &str, key: &[u8]) -> Result<String, String> {
        if key.len() != AES_256_KEY_LEN {
            return Err("invalid_key_length".to_string());
        }
        let cipher =
            Aes256Gcm::new_from_slice(key).map_err(|_| "invalid_key_length".to_string())?;
        let mut nonce_bytes = [0u8; GCM_NONCE_LEN];
        getrandom::getrandom(&mut nonce_bytes).map_err(|_| "encryption_failed".to_string())?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct_and_tag = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|_| "encryption_failed".to_string())?;

        let mut combined = Vec::with_capacity(GCM_NONCE_LEN + ct_and_tag.len());
        combined.extend_from_slice(&nonce_bytes);
        combined.extend_from_slice(&ct_and_tag);
        Ok(base64::engine::general_purpose::STANDARD.encode(&combined))
    }

    /// Decrypts `Base64Std(nonce_12 || ciphertext || tag_16)` using AES-256-GCM.
    /// Returns typed errors without ever leaking keys or plaintexts.
    pub fn decrypt_aes_256_gcm(ciphertext_b64: &str, key: &[u8]) -> Result<String, String> {
        if key.len() != AES_256_KEY_LEN {
            return Err("invalid_key_length".to_string());
        }
        let raw = base64::engine::general_purpose::STANDARD
            .decode(ciphertext_b64.trim())
            .map_err(|_| "invalid_input".to_string())?;
        if raw.len() < GCM_NONCE_LEN + GCM_TAG_LEN {
            return Err("decryption_failed".to_string());
        }
        let (nonce_bytes, ct_and_tag) = raw.split_at(GCM_NONCE_LEN);
        let cipher =
            Aes256Gcm::new_from_slice(key).map_err(|_| "invalid_key_length".to_string())?;
        let nonce = Nonce::from_slice(nonce_bytes);
        let plaintext_bytes = cipher
            .decrypt(nonce, ct_and_tag)
            .map_err(|_| "decryption_failed".to_string())?;
        String::from_utf8(plaintext_bytes).map_err(|_| "decryption_failed".to_string())
    }

    /// Generates cryptographically secure random bytes using the OS CSPRNG.
    pub fn generate_random_bytes(len: usize) -> Result<Vec<u8>, String> {
        if len > MAX_RANDOM_BYTES {
            return Err("invalid_input".to_string());
        }
        let mut buf = vec![0u8; len];
        if len > 0 {
            getrandom::getrandom(&mut buf).map_err(|_| "encryption_failed".to_string())?;
        }
        Ok(buf)
    }
}

impl Default for CryptoPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtPlugin for CryptoPlugin {
    fn manifest(&self) -> &ExtManifest {
        &self.manifest
    }

    fn invoke(&self, fn_name: &str, args: Vec<ExtValue>) -> Result<ExtValue, ExtRuntimeError> {
        let err = |msg: String| ExtRuntimeError::InvocationFailed {
            module_id: self.manifest.id.clone(),
            fn_name: fn_name.to_string(),
            message: msg,
        };

        match fn_name {
            "hmac_sha256_hex" => {
                let data = arg_str(&args, 0).map_err(err)?;
                let secret = arg_str(&args, 1).map_err(err)?;
                let bytes = Self::compute_hmac_bytes(&data, &secret).map_err(err)?;
                Ok(ExtValue::Str(Self::to_hex(&bytes)))
            }
            "hmac_sha256_b64" => {
                let data = arg_str(&args, 0).map_err(err)?;
                let secret = arg_str(&args, 1).map_err(err)?;
                let bytes = Self::compute_hmac_bytes(&data, &secret).map_err(err)?;
                Ok(ExtValue::Str(
                    base64::engine::general_purpose::STANDARD.encode(&bytes),
                ))
            }
            "verify_hmac_sha256" => {
                let data = arg_str(&args, 0).map_err(err)?;
                let secret = arg_str(&args, 1).map_err(err)?;
                let signature = arg_str(&args, 2).map_err(err)?;
                let encoding = arg_str(&args, 3).map_err(err)?;
                let ok = Self::verify_hmac(&data, &secret, &signature, &encoding).map_err(err)?;
                Ok(ExtValue::Bool(ok))
            }
            "assert_hmac_sha256" => {
                let data = arg_str(&args, 0).map_err(err)?;
                let secret = arg_str(&args, 1).map_err(err)?;
                let signature = arg_str(&args, 2).map_err(err)?;
                let encoding = arg_str(&args, 3).map_err(err)?;
                let ok = Self::verify_hmac(&data, &secret, &signature, &encoding).map_err(err)?;
                if ok {
                    Ok(ExtValue::Void)
                } else {
                    Err(err("invalid_signature".to_string()))
                }
            }
            "sha256_hex" => {
                let data = arg_str(&args, 0).map_err(err)?;
                let digest = Sha256::digest(data.as_bytes());
                Ok(ExtValue::Str(Self::to_hex(&digest)))
            }
            "derive_key_pbkdf2_sha256" => {
                let secret = arg_str(&args, 0).map_err(err)?;
                let salt = arg_bytes(&args, 1).map_err(err)?;
                let iterations = arg_u32(&args, 2).map_err(err)?;
                let key_len = arg_u32(&args, 3).map_err(err)? as usize;
                let derived =
                    Self::derive_key_pbkdf2_sha256(&secret, &salt, iterations, key_len)
                        .map_err(err)?;
                Ok(ExtValue::Bytes(derived))
            }
            "encrypt_aes_256_gcm" => {
                let plaintext = arg_str(&args, 0).map_err(err)?;
                let key = arg_bytes(&args, 1).map_err(err)?;
                let ct_b64 = Self::encrypt_aes_256_gcm(&plaintext, &key).map_err(err)?;
                Ok(ExtValue::Str(ct_b64))
            }
            "decrypt_aes_256_gcm" => {
                let ciphertext_b64 = arg_str(&args, 0).map_err(err)?;
                let key = arg_bytes(&args, 1).map_err(err)?;
                let plaintext = Self::decrypt_aes_256_gcm(&ciphertext_b64, &key).map_err(err)?;
                Ok(ExtValue::Str(plaintext))
            }
            "generate_random_bytes" => {
                let len = arg_u32(&args, 0).map_err(err)? as usize;
                let bytes = Self::generate_random_bytes(len).map_err(err)?;
                Ok(ExtValue::Bytes(bytes))
            }
            other => Err(err(format!("unknown function `{other}`"))),
        }
    }
}

fn arg_str(args: &[ExtValue], idx: usize) -> Result<String, String> {
    match args.get(idx) {
        Some(ExtValue::Str(s)) => Ok(s.clone()),
        Some(ExtValue::Bytes(b)) => Ok(String::from_utf8_lossy(b).into_owned()),
        _ => Err("invalid_input".to_string()),
    }
}

fn arg_bytes(args: &[ExtValue], idx: usize) -> Result<Vec<u8>, String> {
    match args.get(idx) {
        Some(ExtValue::Bytes(b)) => Ok(b.clone()),
        Some(ExtValue::List(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    ExtValue::I32(n) if (0..=255).contains(n) => out.push(*n as u8),
                    ExtValue::Ts(n) if (0..=255).contains(n) => out.push(*n as u8),
                    _ => return Err("invalid_input".to_string()),
                }
            }
            Ok(out)
        }
        Some(ExtValue::Str(s)) => Ok(s.as_bytes().to_vec()),
        _ => Err("invalid_input".to_string()),
    }
}

fn arg_u32(args: &[ExtValue], idx: usize) -> Result<u32, String> {
    match args.get(idx) {
        Some(ExtValue::I32(n)) if *n >= 0 => Ok(*n as u32),
        Some(ExtValue::Ts(n)) if *n >= 0 && *n <= u32::MAX as i64 => Ok(*n as u32),
        _ => Err("invalid_input".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4231_test_case_2_hmac_sha256() {
        let plugin = CryptoPlugin::new();
        // RFC 4231 Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        let expected_hex = "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843";
        let res = plugin
            .invoke(
                "hmac_sha256_hex",
                vec![
                    ExtValue::Str("what do ya want for nothing?".into()),
                    ExtValue::Str("Jefe".into()),
                ],
            )
            .unwrap();
        assert_eq!(res, ExtValue::Str(expected_hex.into()));

        let verified = plugin
            .invoke(
                "verify_hmac_sha256",
                vec![
                    ExtValue::Str("what do ya want for nothing?".into()),
                    ExtValue::Str("Jefe".into()),
                    ExtValue::Str(expected_hex.to_uppercase()),
                    ExtValue::Str("hex".into()),
                ],
            )
            .unwrap();
        assert_eq!(verified, ExtValue::Bool(true));

        let bad = plugin.invoke(
            "assert_hmac_sha256",
            vec![
                ExtValue::Str("tampered".into()),
                ExtValue::Str("Jefe".into()),
                ExtValue::Str(expected_hex.into()),
                ExtValue::Str("hex".into()),
            ],
        );
        assert!(bad.is_err());
    }

    #[test]
    fn hmac_sha256_base64_and_sha256_hex() {
        let plugin = CryptoPlugin::new();
        let b64 = plugin
            .invoke(
                "hmac_sha256_b64",
                vec![
                    ExtValue::Str("{\"order_id\":123}".into()),
                    ExtValue::Str("webhook-secret".into()),
                ],
            )
            .unwrap();
        let ExtValue::Str(sig_b64) = b64 else {
            panic!("expected str");
        };

        let ok = plugin
            .invoke(
                "verify_hmac_sha256",
                vec![
                    ExtValue::Str("{\"order_id\":123}".into()),
                    ExtValue::Str("webhook-secret".into()),
                    ExtValue::Str(sig_b64),
                    ExtValue::Str("base64".into()),
                ],
            )
            .unwrap();
        assert_eq!(ok, ExtValue::Bool(true));

        let sha = plugin
            .invoke("sha256_hex", vec![ExtValue::Str("abc".into())])
            .unwrap();
        assert_eq!(
            sha,
            ExtValue::Str(
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into()
            )
        );
    }

    #[test]
    fn all_functions_are_server_only_scope() {
        let plugin = CryptoPlugin::new();
        for (name, sig) in &plugin.manifest().fns {
            assert!(!sig.allows_client(), "`{name}` must not allow client scope");
            assert!(sig.allows_server(), "`{name}` must allow server scope");
        }
    }

    #[test]
    fn pbkdf2_and_aes_256_gcm_roundtrip_and_errors() {
        let plugin = CryptoPlugin::new();
        let salt = b"aion-test-salt-16".to_vec();
        let key_val = plugin
            .invoke(
                "derive_key_pbkdf2_sha256",
                vec![
                    ExtValue::Str("super-secret-passphrase".into()),
                    ExtValue::Bytes(salt.clone()),
                    ExtValue::I32(10_000),
                    ExtValue::I32(32),
                ],
            )
            .unwrap();
        let ExtValue::Bytes(key) = key_val else {
            panic!("expected bytes");
        };
        assert_eq!(key.len(), 32);

        // Encrypt & decrypt UTF-8 text with accents/symbols
        let plaintext = "Póliza contable #2026-001: $12,345.67 MXN — IVA 16%";
        let ct_val = plugin
            .invoke(
                "encrypt_aes_256_gcm",
                vec![ExtValue::Str(plaintext.into()), ExtValue::Bytes(key.clone())],
            )
            .unwrap();
        let ExtValue::Str(ct_b64) = ct_val else {
            panic!("expected str");
        };

        // Raw decoded payload must be nonce(12) + ciphertext(len) + tag(16)
        let raw = base64::engine::general_purpose::STANDARD
            .decode(&ct_b64)
            .unwrap();
        assert_eq!(raw.len(), 12 + plaintext.len() + 16);

        let dec_val = plugin
            .invoke(
                "decrypt_aes_256_gcm",
                vec![ExtValue::Str(ct_b64.clone()), ExtValue::Bytes(key.clone())],
            )
            .unwrap();
        assert_eq!(dec_val, ExtValue::Str(plaintext.into()));

        // Wrong key length -> invalid_key_length
        let bad_len = plugin
            .invoke(
                "encrypt_aes_256_gcm",
                vec![ExtValue::Str("x".into()), ExtValue::Bytes(vec![1; 16])],
            )
            .unwrap_err();
        assert!(bad_len.to_string().contains("invalid_key_length"));

        // Wrong key -> decryption_failed (and must NOT contain plaintext or key)
        let mut wrong_key = key.clone();
        wrong_key[0] ^= 0xff;
        let bad_key_err = plugin
            .invoke(
                "decrypt_aes_256_gcm",
                vec![ExtValue::Str(ct_b64.clone()), ExtValue::Bytes(wrong_key)],
            )
            .unwrap_err()
            .to_string();
        assert!(bad_key_err.contains("decryption_failed"));
        assert!(!bad_key_err.contains(plaintext));

        // Tampered ciphertext -> decryption_failed
        let mut tampered = raw.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        let tampered_b64 = base64::engine::general_purpose::STANDARD.encode(&tampered);
        let tampered_err = plugin
            .invoke(
                "decrypt_aes_256_gcm",
                vec![ExtValue::Str(tampered_b64), ExtValue::Bytes(key.clone())],
            )
            .unwrap_err()
            .to_string();
        assert!(tampered_err.contains("decryption_failed"));

        // Truncated payload -> decryption_failed
        let trunc_b64 = base64::engine::general_purpose::STANDARD.encode(&raw[..20]);
        let trunc_err = plugin
            .invoke(
                "decrypt_aes_256_gcm",
                vec![ExtValue::Str(trunc_b64), ExtValue::Bytes(key.clone())],
            )
            .unwrap_err()
            .to_string();
        assert!(trunc_err.contains("decryption_failed"));

        // Invalid base64 -> invalid_input
        let bad_b64 = plugin
            .invoke(
                "decrypt_aes_256_gcm",
                vec![ExtValue::Str("!!!not-base64!!!".into()), ExtValue::Bytes(key)],
            )
            .unwrap_err()
            .to_string();
        assert!(bad_b64.contains("invalid_input"));

        // Random bytes length & non-determinism
        let r1 = match plugin
            .invoke("generate_random_bytes", vec![ExtValue::I32(32)])
            .unwrap()
        {
            ExtValue::Bytes(b) => b,
            _ => panic!("expected bytes"),
        };
        let r2 = match plugin
            .invoke("generate_random_bytes", vec![ExtValue::I32(32)])
            .unwrap()
        {
            ExtValue::Bytes(b) => b,
            _ => panic!("expected bytes"),
        };
        assert_eq!(r1.len(), 32);
        assert_ne!(r1, r2);
    }

    #[test]
    fn interoperates_byte_for_byte_with_go_crypto_aes_gcm_and_pbkdf2() {
        use std::process::Command;
        if Command::new("go").arg("version").output().is_err() {
            return;
        }

        let tmp = std::env::temp_dir().join(format!(
            "aion_go_crypto_interop_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        let plugin = CryptoPlugin::new();
        let secret = "finanzas-go-to-aion-2026!";
        let salt = b"fixed-salt-01234";
        let iterations: u32 = 10_000;
        let plaintext = "RFC-ABC123456|cuenta:1101-001|saldo:987654.32";

        let aion_key = match plugin
            .invoke(
                "derive_key_pbkdf2_sha256",
                vec![
                    ExtValue::Str(secret.into()),
                    ExtValue::Bytes(salt.to_vec()),
                    ExtValue::I32(iterations as i32),
                    ExtValue::I32(32),
                ],
            )
            .unwrap()
        {
            ExtValue::Bytes(b) => b,
            _ => panic!("expected bytes"),
        };
        let aion_ct_b64 = match plugin
            .invoke(
                "encrypt_aes_256_gcm",
                vec![
                    ExtValue::Str(plaintext.into()),
                    ExtValue::Bytes(aion_key.clone()),
                ],
            )
            .unwrap()
        {
            ExtValue::Str(s) => s,
            _ => panic!("expected str"),
        };

        let go_prog = format!(
            r#"package main

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/pbkdf2"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"fmt"
	"io"
	"os"
)

func main() {{
	secret := {secret:?}
	salt := []byte({salt_str:?})
	iters := {iterations}
	plaintext := {plaintext:?}
	aionCT := {aion_ct_b64:?}

	key, err := pbkdf2.Key(sha256.New, secret, salt, iters, 32)
	if err != nil {{
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}}

	// Decrypt AION ciphertext with Go stdlib AES-256-GCM
	raw, err := base64.StdEncoding.DecodeString(aionCT)
	if err != nil {{
		fmt.Fprintln(os.Stderr, err)
		os.Exit(2)
	}}
	block, err := aes.NewCipher(key)
	if err != nil {{
		fmt.Fprintln(os.Stderr, err)
		os.Exit(3)
	}}
	gcm, err := cipher.NewGCM(block)
	if err != nil {{
		fmt.Fprintln(os.Stderr, err)
		os.Exit(4)
	}}
	nonce, ct := raw[:12], raw[12:]
	dec, err := gcm.Open(nil, nonce, ct, nil)
	if err != nil {{
		fmt.Fprintln(os.Stderr, err)
		os.Exit(5)
	}}
	if string(dec) != plaintext {{
		fmt.Fprintf(os.Stderr, "mismatch: %q != %q\n", string(dec), plaintext)
		os.Exit(6)
	}}

	// Encrypt plaintext with Go stdlib AES-256-GCM
	goNonce := make([]byte, 12)
	if _, err := io.ReadFull(rand.Reader, goNonce); err != nil {{
		fmt.Fprintln(os.Stderr, err)
		os.Exit(7)
	}}
	sealed := gcm.Seal(goNonce, goNonce, []byte(plaintext), nil)
	fmt.Println(hex.EncodeToString(key))
	fmt.Println(base64.StdEncoding.EncodeToString(sealed))
}}
"#,
            secret = secret,
            salt_str = std::str::from_utf8(salt).unwrap(),
            iterations = iterations,
            plaintext = plaintext,
            aion_ct_b64 = aion_ct_b64,
        );
        let go_file = tmp.join("main.go");
        std::fs::write(&go_file, go_prog).unwrap();

        let output = Command::new("go")
            .args(["run", go_file.to_str().unwrap()])
            .output()
            .expect("run go interop program");
        let _ = std::fs::remove_dir_all(&tmp);

        assert!(
            output.status.success(),
            "Go interop failed: stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let mut lines = stdout.lines();
        let go_key_hex = lines.next().unwrap().trim();
        let go_ct_b64 = lines.next().unwrap().trim();

        assert_eq!(CryptoPlugin::to_hex(&aion_key), go_key_hex);

        // Decrypt Go ciphertext with AION
        let aion_dec = plugin
            .invoke(
                "decrypt_aes_256_gcm",
                vec![
                    ExtValue::Str(go_ct_b64.into()),
                    ExtValue::Bytes(aion_key),
                ],
            )
            .unwrap();
        assert_eq!(aion_dec, ExtValue::Str(plaintext.into()));
    }
}
