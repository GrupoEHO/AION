import Foundation
#if canImport(FirebaseCore) && canImport(FirebaseAnalytics)
import FirebaseCore
import FirebaseAnalytics
#endif

final class AionFirebaseAnalyticsService: AionExtService {
    private static var collectionEnabled: Bool = true

    private static func makeError(_ code: String) -> NSError {
        NSError(domain: "AionFirebaseAnalytics", code: 400, userInfo: [NSLocalizedDescriptionKey: code])
    }

    private static func sanitizeName(_ raw: String, maxLen: Int) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let replaced = trimmed.map { ch -> Character in
            (ch.isLetter || ch.isNumber || ch == "_") ? ch : "_"
        }
        return String(replaced.prefix(maxLen))
    }

    private static func sanitizeParams(_ raw: [String: Any]?) -> [String: Any] {
        guard let raw = raw else { return [:] }
        var out: [String: Any] = [:]
        for (k, v) in raw {
            let key = sanitizeName(k, maxLen: 40)
            guard !key.isEmpty else { continue }
            if let b = v as? Bool {
                out[key] = b ? "true" : "false"
            } else if let n = v as? NSNumber {
                out[key] = n
            } else if let s = v as? String {
                out[key] = String(s.prefix(100))
            } else if !(v is NSNull) {
                out[key] = String("\(v)".prefix(100))
            }
        }
        return out
    }

    private static func parseBool(_ val: Any?, fallback: Bool = true) -> Bool {
        if let b = val as? Bool { return b }
        if let n = val as? NSNumber { return n.intValue != 0 }
        if let s = val as? String {
            let lower = s.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if lower == "true" || lower == "1" { return true }
            if lower == "false" || lower == "0" { return false }
        }
        return fallback
    }

    static func invoke(
        method: String,
        args: [Any],
        clientEnv: [String: String],
        completion: @escaping (Result<Any, Error>) -> Void
    ) {
        #if canImport(FirebaseCore) && canImport(FirebaseAnalytics)
        if FirebaseApp.app() == nil,
           Bundle.main.path(forResource: "GoogleService-Info", ofType: "plist") != nil {
            FirebaseApp.configure()
        }
        let hasNativeSdk = FirebaseApp.app() != nil
        #else
        let hasNativeSdk = false
        #endif

        switch method {
        case "init":
            let cfg = args.first as? [String: Any]
            if let enabledVal = cfg?["collection_enabled"] {
                collectionEnabled = parseBool(enabledVal, fallback: true)
            }
            #if canImport(FirebaseCore) && canImport(FirebaseAnalytics)
            if hasNativeSdk {
                Analytics.setAnalyticsCollectionEnabled(collectionEnabled)
                if let uid = (cfg?["user_id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !uid.isEmpty {
                    Analytics.setUserID(uid)
                }
            }
            #endif
            completion(.success(true))

        case "log_event":
            let rawName = args.first.map { "\($0)" } ?? ""
            let eventName = sanitizeName(rawName, maxLen: 40)
            guard !eventName.isEmpty else {
                completion(.failure(makeError("invalid_argument")))
                return
            }
            let params = sanitizeParams(args.count > 1 ? args[1] as? [String: Any] : nil)
            #if canImport(FirebaseCore) && canImport(FirebaseAnalytics)
            if collectionEnabled && hasNativeSdk {
                Analytics.logEvent(eventName, parameters: params)
            }
            #endif
            completion(.success(true))

        case "log_screen_view":
            let screenName = (args.first.map { "\($0)" } ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !screenName.isEmpty else {
                completion(.failure(makeError("invalid_argument")))
                return
            }
            let rawClass = (args.count > 1 ? "\(args[1])" : "").trimmingCharacters(in: .whitespacesAndNewlines)
            let screenClass = rawClass.isEmpty ? screenName : rawClass
            #if canImport(FirebaseCore) && canImport(FirebaseAnalytics)
            if collectionEnabled && hasNativeSdk {
                Analytics.logEvent(
                    AnalyticsEventScreenView,
                    parameters: [
                        AnalyticsParameterScreenName: String(screenName.prefix(100)),
                        AnalyticsParameterScreenClass: String(screenClass.prefix(100))
                    ]
                )
            }
            #endif
            completion(.success(true))

        case "set_user_id":
            let uid = (args.first.map { "\($0)" } ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            #if canImport(FirebaseCore) && canImport(FirebaseAnalytics)
            if hasNativeSdk {
                Analytics.setUserID(uid.isEmpty ? nil : uid)
            }
            #endif
            completion(.success(true))

        case "set_user_property":
            let rawName = args.first.map { "\($0)" } ?? ""
            let propName = sanitizeName(rawName, maxLen: 24)
            guard !propName.isEmpty else {
                completion(.failure(makeError("invalid_argument")))
                return
            }
            let rawVal = args.count > 1 ? "\(args[1])" : ""
            let propVal = rawVal.isEmpty ? nil : String(rawVal.prefix(36))
            #if canImport(FirebaseCore) && canImport(FirebaseAnalytics)
            if hasNativeSdk {
                Analytics.setUserProperty(propVal, forName: propName)
            }
            #endif
            completion(.success(true))

        case "set_collection_enabled":
            let enabled = parseBool(args.first, fallback: true)
            collectionEnabled = enabled
            #if canImport(FirebaseCore) && canImport(FirebaseAnalytics)
            if hasNativeSdk {
                Analytics.setAnalyticsCollectionEnabled(enabled)
            }
            #endif
            completion(.success(true))

        default:
            completion(.failure(makeError("unsupported client method `\(method)`")))
        }
    }
}
