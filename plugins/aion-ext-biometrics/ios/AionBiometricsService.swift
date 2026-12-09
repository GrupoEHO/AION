import Foundation
import LocalAuthentication

/// Native iOS biometric authentication service for AION (`aion/biometrics@1.0.0`).
///
/// Uses Apple's `LocalAuthentication` (`LAContext`) framework to detect Face ID / Touch ID /
/// Optic ID availability and evaluate `.deviceOwnerAuthenticationWithBiometrics`.
final class AionBiometricsService: AionExtService {
    static func invoke(
        method: String,
        args: [Any],
        clientEnv: [String: String],
        completion: @escaping (Result<Any, Error>) -> Void
    ) {
        switch method {
        case "is_available":
            completion(.success(checkAvailability()))
        case "authenticate":
            let title = (args.count > 0 ? args[0] as? String : nil) ?? "Authenticate"
            let subtitle = (args.count > 1 ? args[1] as? String : nil) ?? ""
            let cancelLabel = (args.count > 2 ? args[2] as? String : nil) ?? ""
            authenticate(title: title, subtitle: subtitle, cancelLabel: cancelLabel, completion: completion)
        default:
            completion(.failure(makeError(code: "system_error", message: "Unknown biometrics method `\(method)`")))
        }
    }

    private static func checkAvailability() -> [String: Any] {
        let context = LAContext()
        var authError: NSError?
        let canEvaluate = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &authError)
        let biometryType = biometryTypeName(context.biometryType)

        if canEvaluate {
            return [
                "available": true,
                "enrolled": true,
                "biometry_type": biometryType,
                "status_code": "ready"
            ]
        }

        let statusCode: String
        let enrolled: Bool
        if let laErr = authError as? LAError {
            switch laErr.code {
            case .biometryNotEnrolled:
                statusCode = "not_enrolled"
                enrolled = false
            case .biometryLockout:
                statusCode = "lockout"
                enrolled = true
            case .biometryNotAvailable:
                statusCode = "no_hardware"
                enrolled = false
            default:
                statusCode = "hardware_unavailable"
                enrolled = false
            }
        } else {
            statusCode = "no_hardware"
            enrolled = false
        }

        return [
            "available": false,
            "enrolled": enrolled,
            "biometry_type": biometryType,
            "status_code": statusCode
        ]
    }

    private static func authenticate(
        title: String,
        subtitle: String,
        cancelLabel: String,
        completion: @escaping (Result<Any, Error>) -> Void
    ) {
        let context = LAContext()
        // Strictly biometric authentication (no device passcode fallback button).
        context.localizedFallbackTitle = ""
        if !cancelLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            context.localizedCancelTitle = cancelLabel
        }

        var authError: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &authError) else {
            let mapped = mapLAError(authError)
            completion(.failure(makeError(code: mapped.code, message: mapped.message)))
            return
        }

        let biometryType = biometryTypeName(context.biometryType)
        let trimmedTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedSub = subtitle.trimmingCharacters(in: .whitespacesAndNewlines)
        let reason: String
        if trimmedTitle.isEmpty && trimmedSub.isEmpty {
            reason = "Authenticate with biometrics"
        } else if trimmedSub.isEmpty {
            reason = trimmedTitle
        } else if trimmedTitle.isEmpty {
            reason = trimmedSub
        } else {
            reason = "\(trimmedTitle) — \(trimmedSub)"
        }

        context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: reason) { success, evalError in
            if success {
                completion(.success([
                    "authenticated": true,
                    "biometry_type": biometryType
                ]))
            } else {
                let mapped = mapLAError(evalError as NSError?)
                completion(.failure(makeError(code: mapped.code, message: mapped.message)))
            }
        }
    }

    private static func biometryTypeName(_ type: LABiometryType) -> String {
        switch type {
        case .faceID:
            return "face_id"
        case .touchID:
            return "touch_id"
        default:
            if #available(iOS 17.0, *) {
                if type == .opticID {
                    return "optic_id"
                }
            }
            return "none"
        }
    }

    private static func mapLAError(_ error: NSError?) -> (code: String, message: String) {
        guard let err = error else {
            return ("auth_failed", "Biometric authentication failed")
        }
        let desc = err.localizedDescription
        if let laErr = err as? LAError {
            switch laErr.code {
            case .userCancel, .appCancel, .systemCancel, .userFallback:
                return ("user_cancelled", desc)
            case .authenticationFailed:
                return ("auth_failed", desc)
            case .biometryLockout:
                return ("lockout", desc)
            case .biometryNotEnrolled:
                return ("not_enrolled", desc)
            case .biometryNotAvailable:
                return ("not_available", desc)
            default:
                return ("system_error", desc)
            }
        }
        return ("system_error", desc)
    }

    private static func makeError(code: String, message: String) -> NSError {
        NSError(
            domain: "AionBiometrics",
            code: 1,
            userInfo: [NSLocalizedDescriptionKey: "\(code): \(message)"]
        )
    }
}
