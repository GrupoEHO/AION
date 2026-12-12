pub mod icons;
pub mod manifest;
pub mod registry;
pub mod wasm;
pub mod wit;

pub use icons::*;
pub use manifest::*;
pub use registry::*;
pub use wasm::*;
pub use wit::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn loads_and_validates_mock_manifests() {
        let mongo_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../manifests/aion-mongo-1.2.0.json");
        let auth_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../manifests/aion-firebase-auth-2.0.0.json");

        let mut reg = ExtRegistry::new();
        reg.register_manifest_file(&mongo_path).unwrap();
        reg.register_manifest_file(&auth_path).unwrap();

        let mongo = reg.resolve("aion/mongo", "1.2").unwrap();
        assert_eq!(mongo.ver, "1.2.0");
        assert!(mongo.fns.contains_key("connect"));
        assert!(mongo.fns.contains_key("upd"));

        let auth = reg.resolve("aion/firebase-auth", "2.0").unwrap();
        assert_eq!(auth.ver, "2.0.0");
        assert!(auth.fns.contains_key("verify"));

        let wit = manifest_to_wit(auth);
        assert!(wit.contains("package aion:firebase-auth@2.0.0;"));
        assert!(wit.contains("record auth-user"));
        assert!(wit.contains("verify: func(token: string, project-id: string)"));
    }

    #[test]
    fn rejects_invalid_abi_and_unknown_fields() {
        let bad_abi = r#"{
            "abi": 2,
            "id": "aion/mongo",
            "ver": "1.2.0",
            "caps": ["net"],
            "fns": {}
        }"#;
        assert!(matches!(
            ExtManifest::from_json_str(bad_abi),
            Err(ManifestError::UnsupportedAbi(2))
        ));

        let extra_field = r#"{
            "abi": 1,
            "id": "aion/mongo",
            "ver": "1.2.0",
            "caps": ["net"],
            "unknown_prop": true,
            "fns": {}
        }"#;
        assert!(matches!(
            ExtManifest::from_json_str(extra_field),
            Err(ManifestError::Json(_))
        ));
    }

    #[test]
    fn validates_native_android_camera_and_barcode_manifests() {
        let barcode_json = r#"{
            "abi": 1,
            "id": "aion/barcode",
            "ver": "1.0.0",
            "caps": ["ui", "camera"],
            "types": {
                "BarcodeResult": { "code": "str", "format": "str" }
            },
            "errs": ["E_PERMISSION_DENIED"],
            "fns": {},
            "widgets": {
                "BarcodeScanner": {
                    "args": [
                        { "n": "w", "t": "i32" },
                        { "n": "h", "t": "i32" },
                        { "n": "torch", "t": "bool", "opt": true }
                    ],
                    "events": ["scan", "error"],
                    "event_payloads": {
                        "scan": "@BarcodeResult"
                    }
                }
            },
            "android": {
                "min_sdk": 24,
                "permissions": ["android.permission.CAMERA"],
                "features": [{ "name": "android.hardware.camera.any", "required": false }],
                "dependencies": ["com.google.mlkit:barcode-scanning:17.3.0"],
                "sources": ["android/AionBarcodeScannerView.java"],
                "widget_classes": {
                    "BarcodeScanner": "dev.aion.ext.barcode.AionBarcodeScannerView"
                }
            }
        }"#;
        let m = ExtManifest::from_json_str(barcode_json).unwrap();
        assert!(m.caps.contains(&ExtCapability::Camera));
        assert!(m.android.is_some());

        let bad_traversal = barcode_json.replace(
            "android/AionBarcodeScannerView.java",
            "../evil.java",
        );
        assert!(matches!(
            ExtManifest::from_json_str(&bad_traversal),
            Err(ManifestError::InvalidAndroidSourcePath(_))
        ));
    }

    #[test]
    fn validates_hybrid_client_server_scopes_and_web_ios_android_specs() {
        let hybrid_json = r#"{
            "abi": 1,
            "id": "aion/firebase-auth",
            "ver": "2.2.0",
            "caps": ["net", "env", "crypto", "clock"],
            "types": {
                "AuthSession": { "uid": "str", "id_token": "str" },
                "AuthUser": { "uid": "str", "email": "str" }
            },
            "errs": ["invalid_credentials", "invalid_token"],
            "fns": {
                "sign_in_email": {
                    "args": [
                        { "n": "email", "t": "str" },
                        { "n": "password", "t": "str" },
                        { "n": "api_key", "t": "str" }
                    ],
                    "ret": "@AuthSession",
                    "async": true,
                    "errs": ["invalid_credentials"],
                    "scope": ["client", "server"]
                },
                "verify": {
                    "args": [
                        { "n": "token", "t": "str" },
                        { "n": "project_id", "t": "str" }
                    ],
                    "ret": "@AuthUser",
                    "async": true,
                    "errs": ["invalid_token"],
                    "scope": ["server"]
                }
            },
            "web": {
                "dependencies": { "firebase": "^11.0.0" },
                "sources": ["web/firebase_auth.js"],
                "entry": "web/firebase_auth.js",
                "client_wasm": true
            },
            "android": {
                "min_sdk": 24,
                "dependencies": ["com.google.firebase:firebase-auth:23.1.0"],
                "gradle_plugins": ["com.google.gms.google-services"],
                "config_files": ["google-services.json"],
                "sources": ["android/AionFirebaseAuthService.java"],
                "service_classes": { "default": "dev.aion.ext.firebase.AionFirebaseAuthService" }
            },
            "ios": {
                "min_ios": "15.0",
                "spm_packages": [
                    {
                        "url": "https://github.com/firebase/firebase-ios-sdk.git",
                        "version": "11.0.0",
                        "products": ["FirebaseAuth"]
                    }
                ],
                "sources": ["ios/AionFirebaseAuthService.swift"],
                "resources": ["GoogleService-Info.plist"],
                "service_classes": { "default": "AionFirebaseAuthService" }
            }
        }"#;

        let m = ExtManifest::from_json_str(hybrid_json).unwrap();
        let sign_in = m.fns.get("sign_in_email").unwrap();
        assert!(sign_in.allows_client());
        assert!(sign_in.allows_server());
        let verify = m.fns.get("verify").unwrap();
        assert!(!verify.allows_client());
        assert!(verify.allows_server());
        assert!(m.web.as_ref().unwrap().client_wasm);
        assert_eq!(m.ios.as_ref().unwrap().spm_packages.len(), 1);

        let bad_ios = hybrid_json.replace("ios/AionFirebaseAuthService.swift", "../leak.swift");
        assert!(matches!(
            ExtManifest::from_json_str(&bad_ios),
            Err(ManifestError::InvalidIosSourcePath(_))
        ));
    }

    #[test]
    fn parses_biometrics_manifest_with_capability_and_ios_info_plist() {
        let manifest_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../manifests/aion-biometrics-1.0.0.json");
        let m = ExtManifest::from_file(&manifest_path).expect("parse aion-biometrics manifest");
        assert_eq!(m.id, "aion/biometrics");
        assert_eq!(m.ver, "1.0.0");
        assert!(m.caps.contains(&ExtCapability::Biometrics));
        assert!(m.fns.contains_key("is_available"));
        assert!(m.fns.contains_key("authenticate"));
        let auth = m.fns.get("authenticate").unwrap();
        assert!(auth.allows_client());
        assert!(!auth.allows_server());
        let android = m.android.as_ref().unwrap();
        assert_eq!(android.min_sdk, Some(28));
        assert!(android
            .permissions
            .contains(&"android.permission.USE_BIOMETRIC".to_string()));
        let ios = m.ios.as_ref().unwrap();
        assert!(ios
            .info_plist
            .contains_key("NSFaceIDUsageDescription"));
    }
}
