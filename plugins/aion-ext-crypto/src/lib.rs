use aion_ext::{ExtManifest, ExtPlugin, ExtRuntimeError, ExtValue};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

const MANIFEST_JSON: &str = include_str!("../../../manifests/aion-crypto-1.0.0.json");

type HmacSha256 = Hmac<Sha256>;

/// `ExtPlugin` implementation for `aion/crypto@1.0.0` (HMAC-SHA256, SHA-256, constant-time verify).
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
        let mut mac =
            HmacSha256::new_from_slice(secret.as_bytes()).map_err(|_| "invalid_key".to_string())?;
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
            other => Err(err(format!("unknown function `{other}`"))),
        }
    }
}

fn arg_str(args: &[ExtValue], idx: usize) -> Result<String, String> {
    match args.get(idx) {
        Some(ExtValue::Str(s)) => Ok(s.clone()),
        Some(ExtValue::Bytes(b)) => Ok(String::from_utf8_lossy(b).into_owned()),
        _ => Err(format!("missing or invalid string argument at index {idx}")),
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
}
