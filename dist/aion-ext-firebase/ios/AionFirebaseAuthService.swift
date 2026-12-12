import Foundation
#if canImport(FirebaseCore) && canImport(FirebaseAuth)
import FirebaseCore
import FirebaseAuth
#endif

final class AionFirebaseAuthService: AionExtService {
    private static let defaultItk = "https://identitytoolkit.googleapis.com/v1"
    private static let defaultSec = "https://securetoken.googleapis.com/v1"

    private static func makeError(_ code: String) -> NSError {
        NSError(domain: "AionFirebaseAuth", code: 400, userInfo: [NSLocalizedDescriptionKey: code])
    }

    private static func reqStr(_ args: [Any], _ idx: Int, _ errCode: String) throws -> String {
        guard idx < args.count else { throw makeError(errCode) }
        let s = "\(args[idx])".trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty else { throw makeError(errCode) }
        return s
    }

    private static func optApiKey(_ args: [Any], _ idx: Int, _ clientEnv: [String: String]) -> String {
        if idx < args.count {
            let s = "\(args[idx])".trimmingCharacters(in: .whitespacesAndNewlines)
            if !s.isEmpty { return s }
        }
        return (clientEnv["FIREBASE_API_KEY"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func itkBase(_ clientEnv: [String: String]) -> String {
        let v = (clientEnv["FIREBASE_IDENTITY_TOOLKIT_URL"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return v.isEmpty ? defaultItk : v.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
    }

    private static func secBase(_ clientEnv: [String: String]) -> String {
        let v = (clientEnv["FIREBASE_SECURETOKEN_URL"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return v.isEmpty ? defaultSec : v.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
    }

    private static func mapRestError(_ data: Data) -> String {
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let err = obj["error"] as? [String: Any],
              let msg = err["message"] as? String else {
            return "network_error"
        }
        let code = msg.split(separator: ":").first.map(String.init)?.trimmingCharacters(in: .whitespaces) ?? ""
        switch code {
        case "EMAIL_NOT_FOUND", "USER_NOT_FOUND": return "user_not_found"
        case "INVALID_PASSWORD", "INVALID_LOGIN_CREDENTIALS", "USER_DISABLED": return "invalid_credentials"
        case "EMAIL_EXISTS": return "email_exists"
        case "WEAK_PASSWORD": return "weak_password"
        case "INVALID_EMAIL": return "invalid_email"
        case "TOKEN_EXPIRED": return "expired_token"
        case "INVALID_ID_TOKEN", "INVALID_REFRESH_TOKEN", "INVALID_GRANT_TYPE": return "invalid_token"
        default: return "network_error"
        }
    }

    private static func postJson(urlStr: String, payload: [String: Any], completion: @escaping (Result<[String: Any], Error>) -> Void) {
        guard let url = URL(string: urlStr),
              let body = try? JSONSerialization.data(withJSONObject: payload) else {
            completion(.failure(makeError("network_error")))
            return
        }
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.timeoutInterval = 15
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.httpBody = body
        URLSession.shared.dataTask(with: req) { data, resp, err in
            if err != nil {
                completion(.failure(makeError("network_error")))
                return
            }
            let status = (resp as? HTTPURLResponse)?.statusCode ?? 0
            guard let data = data else {
                completion(.failure(makeError("network_error")))
                return
            }
            if status < 200 || status >= 300 {
                completion(.failure(makeError(mapRestError(data))))
                return
            }
            guard let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                completion(.failure(makeError("network_error")))
                return
            }
            completion(.success(json))
        }.resume()
    }

    private static func parseExpires(_ val: Any?) -> Int {
        if let n = val as? NSNumber { return n.intValue }
        if let s = val as? String, let i = Int(s) { return i }
        return 3600
    }

    static func invoke(
        method: String,
        args: [Any],
        clientEnv: [String: String],
        completion: @escaping (Result<Any, Error>) -> Void
    ) {
        #if canImport(FirebaseCore) && canImport(FirebaseAuth)
        if FirebaseApp.app() == nil,
           Bundle.main.path(forResource: "GoogleService-Info", ofType: "plist") != nil {
            FirebaseApp.configure()
        }
        let hasNativeSdk = FirebaseApp.app() != nil
        #else
        let hasNativeSdk = false
        #endif

        do {
            switch method {
            case "sign_in_email":
                let email = try reqStr(args, 0, "invalid_email")
                let password = try reqStr(args, 1, "invalid_credentials")
                let apiKey = optApiKey(args, 2, clientEnv)
                #if canImport(FirebaseCore) && canImport(FirebaseAuth)
                if hasNativeSdk {
                    Auth.auth().signIn(withEmail: email, password: password) { authRes, err in
                        if let err = err as NSError? {
                            if apiKey.isEmpty {
                                completion(.failure(makeError(mapSdkError(err))))
                                return
                            }
                        } else if let user = authRes?.user {
                            user.getIDToken { tok, _ in
                                completion(.success([
                                    "uid": user.uid,
                                    "email": user.email ?? email,
                                    "id_token": tok ?? "",
                                    "refresh_token": "",
                                    "expires_in": 3600
                                ]))
                            }
                            return
                        }
                        restSignIn(email: email, password: password, apiKey: apiKey, clientEnv: clientEnv, completion: completion)
                    }
                    return
                }
                #endif
                restSignIn(email: email, password: password, apiKey: apiKey, clientEnv: clientEnv, completion: completion)

            case "sign_up_email":
                let email = try reqStr(args, 0, "invalid_email")
                let password = try reqStr(args, 1, "weak_password")
                let apiKey = optApiKey(args, 2, clientEnv)
                #if canImport(FirebaseCore) && canImport(FirebaseAuth)
                if hasNativeSdk {
                    Auth.auth().createUser(withEmail: email, password: password) { authRes, err in
                        if let err = err as NSError? {
                            if apiKey.isEmpty {
                                completion(.failure(makeError(mapSdkError(err))))
                                return
                            }
                        } else if let user = authRes?.user {
                            user.getIDToken { tok, _ in
                                completion(.success([
                                    "uid": user.uid,
                                    "email": user.email ?? email,
                                    "id_token": tok ?? "",
                                    "refresh_token": "",
                                    "expires_in": 3600
                                ]))
                            }
                            return
                        }
                        restSignUp(email: email, password: password, apiKey: apiKey, clientEnv: clientEnv, completion: completion)
                    }
                    return
                }
                #endif
                restSignUp(email: email, password: password, apiKey: apiKey, clientEnv: clientEnv, completion: completion)

            case "refresh_token":
                let refreshTok = try reqStr(args, 0, "invalid_token")
                let apiKey = optApiKey(args, 1, clientEnv)
                guard !apiKey.isEmpty else { throw makeError("unauthorized") }
                let encKey = apiKey.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? apiKey
                postJson(
                    urlStr: "\(secBase(clientEnv))/token?key=\(encKey)",
                    payload: ["grant_type": "refresh_token", "refresh_token": refreshTok]
                ) { res in
                    completion(res.map { d in
                        [
                            "uid": d["user_id"] as? String ?? "",
                            "email": "",
                            "id_token": d["id_token"] as? String ?? "",
                            "refresh_token": d["refresh_token"] as? String ?? refreshTok,
                            "expires_in": parseExpires(d["expires_in"])
                        ]
                    })
                }

            case "send_password_reset":
                let email = try reqStr(args, 0, "invalid_email")
                let apiKey = optApiKey(args, 1, clientEnv)
                #if canImport(FirebaseCore) && canImport(FirebaseAuth)
                if hasNativeSdk {
                    Auth.auth().sendPasswordReset(withEmail: email) { err in
                        if let err = err as NSError? {
                            completion(.failure(makeError(mapSdkError(err))))
                        } else {
                            completion(.success(NSNull()))
                        }
                    }
                    return
                }
                #endif
                guard !apiKey.isEmpty else { throw makeError("unauthorized") }
                let encKey = apiKey.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? apiKey
                postJson(
                    urlStr: "\(itkBase(clientEnv))/accounts:sendOobCode?key=\(encKey)",
                    payload: ["requestType": "PASSWORD_RESET", "email": email]
                ) { res in
                    completion(res.map { _ in NSNull() })
                }

            case "get_user":
                let idToken = try reqStr(args, 0, "invalid_token")
                let apiKey = optApiKey(args, 1, clientEnv)
                guard !apiKey.isEmpty else { throw makeError("unauthorized") }
                let encKey = apiKey.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? apiKey
                postJson(
                    urlStr: "\(itkBase(clientEnv))/accounts:lookup?key=\(encKey)",
                    payload: ["idToken": idToken]
                ) { res in
                    switch res {
                    case .failure(let e): completion(.failure(e))
                    case .success(let d):
                        guard let users = d["users"] as? [[String: Any]], let u = users.first else {
                            completion(.failure(makeError("user_not_found")))
                            return
                        }
                        completion(.success([
                            "uid": u["localId"] as? String ?? "",
                            "email": u["email"] as? String ?? "",
                            "display_name": u["displayName"] as? String ?? "",
                            "photo_url": u["photoUrl"] as? String ?? "",
                            "verified": (u["emailVerified"] as? Bool) ?? false
                        ]))
                    }
                }

            case "update_profile":
                let idToken = try reqStr(args, 0, "invalid_token")
                let displayName = args.count > 1 ? "\(args[1])" : ""
                let photoUrl = args.count > 2 ? "\(args[2])" : ""
                let apiKey = optApiKey(args, 3, clientEnv)
                guard !apiKey.isEmpty else { throw makeError("unauthorized") }
                let encKey = apiKey.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? apiKey
                postJson(
                    urlStr: "\(itkBase(clientEnv))/accounts:update?key=\(encKey)",
                    payload: [
                        "idToken": idToken,
                        "displayName": displayName,
                        "photoUrl": photoUrl,
                        "returnSecureToken": false
                    ]
                ) { res in
                    completion(res.map { d in
                        [
                            "uid": d["localId"] as? String ?? "",
                            "email": d["email"] as? String ?? "",
                            "display_name": d["displayName"] as? String ?? displayName,
                            "photo_url": d["photoUrl"] as? String ?? photoUrl,
                            "verified": (d["emailVerified"] as? Bool) ?? false
                        ]
                    })
                }

            case "delete_account":
                let idToken = try reqStr(args, 0, "invalid_token")
                let apiKey = optApiKey(args, 1, clientEnv)
                guard !apiKey.isEmpty else { throw makeError("unauthorized") }
                let encKey = apiKey.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? apiKey
                postJson(
                    urlStr: "\(itkBase(clientEnv))/accounts:delete?key=\(encKey)",
                    payload: ["idToken": idToken]
                ) { res in
                    completion(res.map { _ in NSNull() })
                }

            default:
                completion(.failure(makeError("unsupported client method `\(method)`")))
            }
        } catch {
            completion(.failure(error))
        }
    }

    private static func restSignIn(email: String, password: String, apiKey: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        guard !apiKey.isEmpty else {
            completion(.failure(makeError("unauthorized")))
            return
        }
        let encKey = apiKey.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? apiKey
        postJson(
            urlStr: "\(itkBase(clientEnv))/accounts:signInWithPassword?key=\(encKey)",
            payload: ["email": email, "password": password, "returnSecureToken": true]
        ) { res in
            completion(res.map { d in
                [
                    "uid": d["localId"] as? String ?? "",
                    "email": d["email"] as? String ?? email,
                    "id_token": d["idToken"] as? String ?? "",
                    "refresh_token": d["refreshToken"] as? String ?? "",
                    "expires_in": parseExpires(d["expiresIn"])
                ]
            })
        }
    }

    private static func restSignUp(email: String, password: String, apiKey: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        guard !apiKey.isEmpty else {
            completion(.failure(makeError("unauthorized")))
            return
        }
        let encKey = apiKey.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? apiKey
        postJson(
            urlStr: "\(itkBase(clientEnv))/accounts:signUp?key=\(encKey)",
            payload: ["email": email, "password": password, "returnSecureToken": true]
        ) { res in
            completion(res.map { d in
                [
                    "uid": d["localId"] as? String ?? "",
                    "email": d["email"] as? String ?? email,
                    "id_token": d["idToken"] as? String ?? "",
                    "refresh_token": d["refreshToken"] as? String ?? "",
                    "expires_in": parseExpires(d["expiresIn"])
                ]
            })
        }
    }

    #if canImport(FirebaseCore) && canImport(FirebaseAuth)
    private static func mapSdkError(_ err: NSError) -> String {
        switch err.code {
        case AuthErrorCode.userNotFound.rawValue: return "user_not_found"
        case AuthErrorCode.wrongPassword.rawValue, AuthErrorCode.userDisabled.rawValue: return "invalid_credentials"
        case AuthErrorCode.emailAlreadyInUse.rawValue: return "email_exists"
        case AuthErrorCode.weakPassword.rawValue: return "weak_password"
        case AuthErrorCode.invalidEmail.rawValue: return "invalid_email"
        case AuthErrorCode.userTokenExpired.rawValue: return "expired_token"
        case AuthErrorCode.invalidUserToken.rawValue: return "invalid_token"
        default: return "network_error"
        }
    }
    #endif
}
