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
}
