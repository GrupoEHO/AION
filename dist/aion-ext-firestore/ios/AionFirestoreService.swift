import Foundation
#if canImport(FirebaseCore) && canImport(FirebaseFirestore)
import FirebaseCore
import FirebaseFirestore
#endif

/// Native iOS bridge for aion/firestore@1.0.0.
/// Uses FirebaseFirestore when GoogleService-Info.plist / FirebaseApp is configured
/// (unless overridden by an explicit token or FIRESTORE_API_URL), otherwise
/// executes requests directly against Firestore REST API v1.
final class AionFirestoreService: AionExtService {
    private static let defaultBaseURL = "https://firestore.googleapis.com/v1"

    static func invoke(
        method: String,
        args: [Any],
        clientEnv: [String: String],
        completion: @escaping (Result<Any, Error>) -> Void
    ) {
        switch method {
        case "get_doc":
            let projectId = argString(args, 0)
            let collection = argString(args, 1)
            let docId = argString(args, 2)
            let token = optToken(args, 3, clientEnv: clientEnv)
            if shouldUseNativeSDK(token: token, clientEnv: clientEnv) {
                nativeGetDoc(collection: collection, docId: docId, clientEnv: clientEnv, completion: completion)
            } else {
                restGetDoc(projectId: projectId, collection: collection, docId: docId, token: token, clientEnv: clientEnv, completion: completion)
            }

        case "set_doc":
            let projectId = argString(args, 0)
            let collection = argString(args, 1)
            let docId = argString(args, 2)
            guard let data = args.count > 3 ? (args[3] as? [String: Any]) : nil else {
                completion(.failure(makeError("invalid_argument", "data must be a map")))
                return
            }
            let token = optToken(args, 4, clientEnv: clientEnv)
            if shouldUseNativeSDK(token: token, clientEnv: clientEnv) {
                nativeSetDoc(collection: collection, docId: docId, data: data, clientEnv: clientEnv, completion: completion)
            } else {
                restSetDoc(projectId: projectId, collection: collection, docId: docId, data: data, token: token, clientEnv: clientEnv, completion: completion)
            }

        case "add_doc":
            let projectId = argString(args, 0)
            let collection = argString(args, 1)
            guard let data = args.count > 2 ? (args[2] as? [String: Any]) : nil else {
                completion(.failure(makeError("invalid_argument", "data must be a map")))
                return
            }
            let token = optToken(args, 3, clientEnv: clientEnv)
            if shouldUseNativeSDK(token: token, clientEnv: clientEnv) {
                nativeAddDoc(collection: collection, data: data, clientEnv: clientEnv, completion: completion)
            } else {
                restAddDoc(projectId: projectId, collection: collection, data: data, token: token, clientEnv: clientEnv, completion: completion)
            }

        case "update_doc":
            let projectId = argString(args, 0)
            let collection = argString(args, 1)
            let docId = argString(args, 2)
            guard let data = args.count > 3 ? (args[3] as? [String: Any]) : nil else {
                completion(.failure(makeError("invalid_argument", "data must be a map")))
                return
            }
            let token = optToken(args, 4, clientEnv: clientEnv)
            if shouldUseNativeSDK(token: token, clientEnv: clientEnv) {
                nativeUpdateDoc(collection: collection, docId: docId, data: data, clientEnv: clientEnv, completion: completion)
            } else {
                restUpdateDoc(projectId: projectId, collection: collection, docId: docId, data: data, token: token, clientEnv: clientEnv, completion: completion)
            }

        case "delete_doc":
            let projectId = argString(args, 0)
            let collection = argString(args, 1)
            let docId = argString(args, 2)
            let token = optToken(args, 3, clientEnv: clientEnv)
            if shouldUseNativeSDK(token: token, clientEnv: clientEnv) {
                nativeDeleteDoc(collection: collection, docId: docId, clientEnv: clientEnv, completion: completion)
            } else {
                restDeleteDoc(projectId: projectId, collection: collection, docId: docId, token: token, clientEnv: clientEnv, completion: completion)
            }

        case "list_docs":
            let projectId = argString(args, 0)
            let collection = argString(args, 1)
            let limit = argInt(args, 2, defaultValue: 100)
            let token = optToken(args, 3, clientEnv: clientEnv)
            if shouldUseNativeSDK(token: token, clientEnv: clientEnv) {
                nativeListDocs(collection: collection, limit: limit, clientEnv: clientEnv, completion: completion)
            } else {
                restListDocs(projectId: projectId, collection: collection, limit: limit, token: token, clientEnv: clientEnv, completion: completion)
            }

        case "query_eq":
            let projectId = argString(args, 0)
            let collection = argString(args, 1)
            let field = argString(args, 2)
            let value: Any = args.count > 3 ? args[3] : NSNull()
            let limit = argInt(args, 4, defaultValue: 100)
            let token = optToken(args, 5, clientEnv: clientEnv)
            if shouldUseNativeSDK(token: token, clientEnv: clientEnv) {
                nativeQueryEq(collection: collection, field: field, value: value, limit: limit, clientEnv: clientEnv, completion: completion)
            } else {
                restQueryEq(projectId: projectId, collection: collection, field: field, value: value, limit: limit, token: token, clientEnv: clientEnv, completion: completion)
            }

        default:
            completion(.failure(makeError("invalid_argument", "Unsupported method on aion/firestore: \(method)")))
        }
    }

    private static func argString(_ args: [Any], _ index: Int) -> String {
        guard index < args.count else { return "" }
        if let s = args[index] as? String { return s }
        if args[index] is NSNull { return "" }
        return String(describing: args[index])
    }

    private static func argInt(_ args: [Any], _ index: Int, defaultValue: Int) -> Int {
        guard index < args.count else { return defaultValue }
        if let i = args[index] as? Int, i > 0 { return i }
        if let d = args[index] as? Double, d > 0 { return Int(d) }
        return defaultValue
    }

    private static func optToken(_ args: [Any], _ index: Int, clientEnv: [String: String]) -> String {
        let argVal = argString(args, index).trimmingCharacters(in: .whitespacesAndNewlines)
        if !argVal.isEmpty { return argVal }
        return (clientEnv["FIRESTORE_AUTH_TOKEN"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func makeError(_ code: String, _ message: String) -> NSError {
        NSError(domain: "AionFirestoreService.\(code)", code: -1, userInfo: [NSLocalizedDescriptionKey: "\(code): \(message)"])
    }

    private static func shouldUseNativeSDK(token: String, clientEnv: [String: String]) -> Bool {
        if !token.isEmpty { return false }
        if let customUrl = clientEnv["FIRESTORE_API_URL"], !customUrl.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return false
        }
        #if canImport(FirebaseCore) && canImport(FirebaseFirestore)
        if FirebaseApp.app() == nil, Bundle.main.path(forResource: "GoogleService-Info", ofType: "plist") != nil {
            FirebaseApp.configure()
        }
        return FirebaseApp.app() != nil
        #else
        return false
        #endif
    }

    // MARK: - FirebaseFirestore SDK path

    #if canImport(FirebaseCore) && canImport(FirebaseFirestore)
    private static func firestoreInstance(clientEnv: [String: String]) -> Firestore {
        let dbId = (clientEnv["FIRESTORE_DATABASE_ID"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if !dbId.isEmpty && dbId != "(default)", let app = FirebaseApp.app() {
            return Firestore.firestore(app: app, database: dbId)
        }
        return Firestore.firestore()
    }

    private static func mapSDKError(_ error: Error) -> NSError {
        let nsErr = error as NSError
        if nsErr.domain == FirestoreErrorDomain {
            switch nsErr.code {
            case FirestoreErrorCode.notFound.rawValue:
                return makeError("not_found", nsErr.localizedDescription)
            case FirestoreErrorCode.permissionDenied.rawValue, FirestoreErrorCode.unauthenticated.rawValue:
                return makeError("unauthorized", nsErr.localizedDescription)
            case FirestoreErrorCode.invalidArgument.rawValue:
                return makeError("invalid_argument", nsErr.localizedDescription)
            default:
                break
            }
        }
        return makeError("network_error", error.localizedDescription)
    }

    private static func stripId(_ data: [String: Any]) -> [String: Any] {
        var copy = data
        copy.removeValue(forKey: "_id")
        return copy
    }

    private static func snapshotToDict(_ snap: DocumentSnapshot) -> [String: Any] {
        var out = snap.data() ?? [:]
        out["_id"] = snap.documentID
        return out
    }
    #endif

    private static func nativeGetDoc(collection: String, docId: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        #if canImport(FirebaseCore) && canImport(FirebaseFirestore)
        firestoreInstance(clientEnv: clientEnv).collection(collection).document(docId).getDocument { snap, err in
            if let err = err { completion(.failure(mapSDKError(err))); return }
            guard let snap = snap, snap.exists else {
                completion(.failure(makeError("not_found", "Document does not exist")))
                return
            }
            completion(.success(snapshotToDict(snap)))
        }
        #else
        completion(.failure(makeError("network_error", "FirebaseFirestore not linked")))
        #endif
    }

    private static func nativeSetDoc(collection: String, docId: String, data: [String: Any], clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        #if canImport(FirebaseCore) && canImport(FirebaseFirestore)
        let ref = firestoreInstance(clientEnv: clientEnv).collection(collection).document(docId)
        let clean = stripId(data)
        ref.setData(clean) { err in
            if let err = err { completion(.failure(mapSDKError(err))); return }
            var result = clean
            result["_id"] = docId
            completion(.success(result))
        }
        #else
        completion(.failure(makeError("network_error", "FirebaseFirestore not linked")))
        #endif
    }

    private static func nativeAddDoc(collection: String, data: [String: Any], clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        #if canImport(FirebaseCore) && canImport(FirebaseFirestore)
        let clean = stripId(data)
        var ref: DocumentReference?
        ref = firestoreInstance(clientEnv: clientEnv).collection(collection).addDocument(data: clean) { err in
            if let err = err { completion(.failure(mapSDKError(err))); return }
            var result = clean
            result["_id"] = ref?.documentID ?? ""
            completion(.success(result))
        }
        #else
        completion(.failure(makeError("network_error", "FirebaseFirestore not linked")))
        #endif
    }

    private static func nativeUpdateDoc(collection: String, docId: String, data: [String: Any], clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        #if canImport(FirebaseCore) && canImport(FirebaseFirestore)
        let clean = stripId(data)
        if clean.isEmpty {
            completion(.failure(makeError("invalid_argument", "update_doc requires at least one non-_id field")))
            return
        }
        let ref = firestoreInstance(clientEnv: clientEnv).collection(collection).document(docId)
        ref.updateData(clean) { err in
            if let err = err { completion(.failure(mapSDKError(err))); return }
            ref.getDocument { snap, getErr in
                if let getErr = getErr { completion(.failure(mapSDKError(getErr))); return }
                if let snap = snap {
                    completion(.success(snapshotToDict(snap)))
                } else {
                    var res = clean
                    res["_id"] = docId
                    completion(.success(res))
                }
            }
        }
        #else
        completion(.failure(makeError("network_error", "FirebaseFirestore not linked")))
        #endif
    }

    private static func nativeDeleteDoc(collection: String, docId: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        #if canImport(FirebaseCore) && canImport(FirebaseFirestore)
        firestoreInstance(clientEnv: clientEnv).collection(collection).document(docId).delete { err in
            if let err = err { completion(.failure(mapSDKError(err))); return }
            completion(.success(NSNull()))
        }
        #else
        completion(.failure(makeError("network_error", "FirebaseFirestore not linked")))
        #endif
    }

    private static func nativeListDocs(collection: String, limit: Int, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        #if canImport(FirebaseCore) && canImport(FirebaseFirestore)
        firestoreInstance(clientEnv: clientEnv).collection(collection).limit(to: limit).getDocuments { qs, err in
            if let err = err { completion(.failure(mapSDKError(err))); return }
            let docs = (qs?.documents ?? []).map { snapshotToDict($0) }
            completion(.success(docs))
        }
        #else
        completion(.failure(makeError("network_error", "FirebaseFirestore not linked")))
        #endif
    }

    private static func nativeQueryEq(collection: String, field: String, value: Any, limit: Int, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        #if canImport(FirebaseCore) && canImport(FirebaseFirestore)
        firestoreInstance(clientEnv: clientEnv).collection(collection)
            .whereField(field, isEqualTo: value)
            .limit(to: limit)
            .getDocuments { qs, err in
                if let err = err { completion(.failure(mapSDKError(err))); return }
                let docs = (qs?.documents ?? []).map { snapshotToDict($0) }
                completion(.success(docs))
            }
        #else
        completion(.failure(makeError("network_error", "FirebaseFirestore not linked")))
        #endif
    }

    // MARK: - Firestore REST API v1 Fallback

    private static func baseURL(_ clientEnv: [String: String]) -> String {
        var base = (clientEnv["FIRESTORE_API_URL"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if base.isEmpty { base = defaultBaseURL }
        while base.hasSuffix("/") { base.removeLast() }
        return base
    }

    private static func dbId(_ clientEnv: [String: String]) -> String {
        let id = (clientEnv["FIRESTORE_DATABASE_ID"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return id.isEmpty ? "(default)" : id
    }

    private static func enc(_ seg: String) -> String {
        seg.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? seg
    }

    private static func docsRoot(_ clientEnv: [String: String], projectId: String) -> String {
        "\(baseURL(clientEnv))/projects/\(enc(projectId))/databases/\(enc(dbId(clientEnv)))/documents"
    }

    private static func collectionURL(_ clientEnv: [String: String], projectId: String, collection: String) -> String {
        let root = docsRoot(clientEnv, projectId: projectId)
        let parts = collection.split(separator: "/").map { enc(String($0)) }
        return parts.isEmpty ? root : "\(root)/\(parts.joined(separator: "/"))"
    }

    private static func docURL(_ clientEnv: [String: String], projectId: String, collection: String, docId: String) -> String {
        "\(collectionURL(clientEnv, projectId: projectId, collection: collection))/\(enc(docId))"
    }

    private static func jsonToFsValue(_ val: Any) -> [String: Any] {
        if val is NSNull {
            return ["nullValue": NSNull()]
        }
        if let n = val as? NSNumber {
            if CFGetTypeID(n) == CFBooleanGetTypeID() {
                return ["booleanValue": n.boolValue]
            }
            let objCType = String(cString: n.objCType)
            if objCType == "f" || objCType == "d" {
                let d = n.doubleValue
                if d == rint(d) && d.isFinite && abs(d) < Double(Int64.max) {
                    return ["integerValue": String(Int64(d))]
                }
                return ["doubleValue": d]
            }
            return ["integerValue": String(n.int64Value)]
        }
        if let s = val as? String {
            return ["stringValue": s]
        }
        if let arr = val as? [Any] {
            return ["arrayValue": ["values": arr.map(jsonToFsValue)]]
        }
        if let dict = val as? [String: Any] {
            return ["mapValue": ["fields": mapToFsFields(dict, stripId: false)]]
        }
        return ["stringValue": String(describing: val)]
    }

    private static func mapToFsFields(_ dict: [String: Any], stripId: Bool) -> [String: Any] {
        var fields: [String: Any] = [:]
        for (k, v) in dict {
            if stripId && k == "_id" { continue }
            fields[k] = jsonToFsValue(v)
        }
        return fields
    }

    private static func fsValueToJson(_ val: [String: Any]) -> Any {
        if val["nullValue"] != nil { return NSNull() }
        if let b = val["booleanValue"] as? Bool { return b }
        if let iStr = val["integerValue"] as? String {
            return Int64(iStr) ?? iStr
        }
        if let d = val["doubleValue"] as? Double { return d }
        if let s = val["stringValue"] as? String { return s }
        if let s = val["timestampValue"] as? String { return s }
        if let s = val["referenceValue"] as? String { return s }
        if let s = val["bytesValue"] as? String { return s }
        if let arrObj = val["arrayValue"] as? [String: Any],
           let values = arrObj["values"] as? [[String: Any]] {
            return values.map(fsValueToJson)
        }
        if let mapObj = val["mapValue"] as? [String: Any],
           let fields = mapObj["fields"] as? [String: Any] {
            var out: [String: Any] = [:]
            for (k, v) in fields {
                if let sub = v as? [String: Any] {
                    out[k] = fsValueToJson(sub)
                }
            }
            return out
        }
        return NSNull()
    }

    private static func fsDocToDict(_ doc: [String: Any]) -> [String: Any] {
        var out: [String: Any] = [:]
        if let name = doc["name"] as? String, let last = name.split(separator: "/").last {
            out["_id"] = String(last)
        }
        if let fields = doc["fields"] as? [String: Any] {
            for (k, v) in fields {
                if let sub = v as? [String: Any] {
                    out[k] = fsValueToJson(sub)
                }
            }
        }
        return out
    }

    private static func httpRequest(
        urlString: String,
        method: String,
        token: String,
        body: Any?,
        completion: @escaping (Result<Any, Error>) -> Void
    ) {
        guard let url = URL(string: urlString) else {
            completion(.failure(makeError("invalid_argument", "Invalid URL: \(urlString)")))
            return
        }
        var req = URLRequest(url: url)
        req.httpMethod = method
        req.timeoutInterval = 20
        if !token.isEmpty {
            let headerVal = token.hasPrefix("Bearer ") ? token : "Bearer \(token)"
            req.setValue(headerVal, forHTTPHeaderField: "Authorization")
        }
        if let body = body {
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            do {
                req.httpBody = try JSONSerialization.data(withJSONObject: body, options: [])
            } catch {
                completion(.failure(makeError("invalid_argument", error.localizedDescription)))
                return
            }
        }

        URLSession.shared.dataTask(with: req) { data, response, err in
            if let err = err {
                completion(.failure(makeError("network_error", err.localizedDescription)))
                return
            }
            let status = (response as? HTTPURLResponse)?.statusCode ?? 0
            let rawText = data.flatMap { String(data: $0, encoding: .utf8) } ?? ""
            guard (200..<300).contains(status) else {
                let code: String
                switch status {
                case 404: code = "not_found"
                case 401, 403: code = "unauthorized"
                case 400: code = "invalid_argument"
                default: code = "network_error"
                }
                completion(.failure(makeError(code, rawText.isEmpty ? "HTTP \(status)" : rawText)))
                return
            }
            guard let data = data, !data.isEmpty else {
                completion(.success([String: Any]()))
                return
            }
            do {
                let parsed = try JSONSerialization.jsonObject(with: data, options: [])
                completion(.success(parsed))
            } catch {
                completion(.failure(makeError("network_error", error.localizedDescription)))
            }
        }.resume()
    }

    private static func restGetDoc(projectId: String, collection: String, docId: String, token: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        let url = docURL(clientEnv, projectId: projectId, collection: collection, docId: docId)
        httpRequest(urlString: url, method: "GET", token: token, body: nil) { res in
            completion(res.map { ($0 as? [String: Any]).map(fsDocToDict) ?? [:] })
        }
    }

    private static func restSetDoc(projectId: String, collection: String, docId: String, data: [String: Any], token: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        let url = docURL(clientEnv, projectId: projectId, collection: collection, docId: docId)
        let payload = ["fields": mapToFsFields(data, stripId: true)]
        httpRequest(urlString: url, method: "PATCH", token: token, body: payload) { res in
            completion(res.map { ($0 as? [String: Any]).map(fsDocToDict) ?? [:] })
        }
    }

    private static func restAddDoc(projectId: String, collection: String, data: [String: Any], token: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        let url = collectionURL(clientEnv, projectId: projectId, collection: collection)
        let payload = ["fields": mapToFsFields(data, stripId: true)]
        httpRequest(urlString: url, method: "POST", token: token, body: payload) { res in
            completion(res.map { ($0 as? [String: Any]).map(fsDocToDict) ?? [:] })
        }
    }

    private static func restUpdateDoc(projectId: String, collection: String, docId: String, data: [String: Any], token: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        let keys = data.keys.filter { $0 != "_id" }
        guard !keys.isEmpty else {
            completion(.failure(makeError("invalid_argument", "update_doc requires at least one non-_id field")))
            return
        }
        let mask = keys.map {
            let k = $0.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? $0
            return "updateMask.fieldPaths=\(k)"
        }.joined(separator: "&")
        let url = "\(docURL(clientEnv, projectId: projectId, collection: collection, docId: docId))?\(mask)"
        let payload = ["fields": mapToFsFields(data, stripId: true)]
        httpRequest(urlString: url, method: "PATCH", token: token, body: payload) { res in
            completion(res.map { ($0 as? [String: Any]).map(fsDocToDict) ?? [:] })
        }
    }

    private static func restDeleteDoc(projectId: String, collection: String, docId: String, token: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        let url = docURL(clientEnv, projectId: projectId, collection: collection, docId: docId)
        httpRequest(urlString: url, method: "DELETE", token: token, body: nil) { res in
            completion(res.map { _ in NSNull() })
        }
    }

    private static func restListDocs(projectId: String, collection: String, limit: Int, token: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        let url = "\(collectionURL(clientEnv, projectId: projectId, collection: collection))?pageSize=\(limit)"
        httpRequest(urlString: url, method: "GET", token: token, body: nil) { res in
            completion(res.map { parsed in
                let dict = parsed as? [String: Any]
                let docs = dict?["documents"] as? [[String: Any]] ?? []
                return docs.map(fsDocToDict)
            })
        }
    }

    private static func restQueryEq(projectId: String, collection: String, field: String, value: Any, limit: Int, token: String, clientEnv: [String: String], completion: @escaping (Result<Any, Error>) -> Void) {
        let segments = collection.split(separator: "/").map(String.init)
        guard let collectionId = segments.last else {
            completion(.failure(makeError("invalid_argument", "collection is required")))
            return
        }
        let parentSegments = segments.dropLast().map(enc)
        let root = docsRoot(clientEnv, projectId: projectId)
        let parent = parentSegments.isEmpty ? root : "\(root)/\(parentSegments.joined(separator: "/"))"
        let url = "\(parent):runQuery"
        let payload: [String: Any] = [
            "structuredQuery": [
                "from": [["collectionId": collectionId]],
                "where": [
                    "fieldFilter": [
                        "field": ["fieldPath": field],
                        "op": "EQUAL",
                        "value": jsonToFsValue(value),
                    ]
                ],
                "limit": limit,
            ]
        ]
        httpRequest(urlString: url, method: "POST", token: token, body: payload) { res in
            completion(res.map { parsed in
                let rows = parsed as? [[String: Any]] ?? []
                return rows.compactMap { ($0["document"] as? [String: Any]).map(fsDocToJsonFallback) }
            })
        }
    }

    private static func fsDocToJsonFallback(_ doc: [String: Any]) -> [String: Any] {
        fsDocToDict(doc)
    }
}
