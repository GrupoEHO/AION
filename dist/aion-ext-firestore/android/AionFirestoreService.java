package dev.aion.ext.firestore;

import com.google.android.gms.tasks.Tasks;
import com.google.firebase.FirebaseApp;
import com.google.firebase.firestore.CollectionReference;
import com.google.firebase.firestore.DocumentReference;
import com.google.firebase.firestore.DocumentSnapshot;
import com.google.firebase.firestore.FirebaseFirestore;
import com.google.firebase.firestore.FirebaseFirestoreException;
import com.google.firebase.firestore.QuerySnapshot;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.Iterator;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutionException;

import dev.aion.app.AionExtHost;

/**
 * Native Android client bridge for aion/firestore@1.0.0.
 *
 * Uses FirebaseFirestore (when FirebaseApp is configured via google-services.json
 * and no custom REST override/token is supplied) and falls back cleanly to
 * Firestore REST API v1 when token/FIRESTORE_API_URL overrides are provided.
 */
public final class AionFirestoreService {
    private static final String DEFAULT_BASE_URL = "https://firestore.googleapis.com/v1";

    private AionFirestoreService() {}

    public static Object invoke(AionExtHost host, String method, JSONArray args) throws Exception {
        if ("get_doc".equals(method)) {
            String projectId = args.optString(0, "");
            String collection = args.optString(1, "");
            String docId = args.optString(2, "");
            String token = optNonEmpty(args, 3, host.getClientEnv("FIRESTORE_AUTH_TOKEN"));
            if (shouldUseNativeSdk(host, token)) {
                return nativeGetDoc(host, collection, docId);
            }
            return restGetDoc(host, projectId, collection, docId, token);
        }
        if ("set_doc".equals(method)) {
            String projectId = args.optString(0, "");
            String collection = args.optString(1, "");
            String docId = args.optString(2, "");
            JSONObject data = args.optJSONObject(3);
            if (data == null) throw new IllegalArgumentException("invalid_argument: data must be a map");
            String token = optNonEmpty(args, 4, host.getClientEnv("FIRESTORE_AUTH_TOKEN"));
            if (shouldUseNativeSdk(host, token)) {
                return nativeSetDoc(host, collection, docId, data);
            }
            return restSetDoc(host, projectId, collection, docId, data, token);
        }
        if ("add_doc".equals(method)) {
            String projectId = args.optString(0, "");
            String collection = args.optString(1, "");
            JSONObject data = args.optJSONObject(2);
            if (data == null) throw new IllegalArgumentException("invalid_argument: data must be a map");
            String token = optNonEmpty(args, 3, host.getClientEnv("FIRESTORE_AUTH_TOKEN"));
            if (shouldUseNativeSdk(host, token)) {
                return nativeAddDoc(host, collection, data);
            }
            return restAddDoc(host, projectId, collection, data, token);
        }
        if ("update_doc".equals(method)) {
            String projectId = args.optString(0, "");
            String collection = args.optString(1, "");
            String docId = args.optString(2, "");
            JSONObject data = args.optJSONObject(3);
            if (data == null) throw new IllegalArgumentException("invalid_argument: data must be a map");
            String token = optNonEmpty(args, 4, host.getClientEnv("FIRESTORE_AUTH_TOKEN"));
            if (shouldUseNativeSdk(host, token)) {
                return nativeUpdateDoc(host, collection, docId, data);
            }
            return restUpdateDoc(host, projectId, collection, docId, data, token);
        }
        if ("delete_doc".equals(method)) {
            String projectId = args.optString(0, "");
            String collection = args.optString(1, "");
            String docId = args.optString(2, "");
            String token = optNonEmpty(args, 3, host.getClientEnv("FIRESTORE_AUTH_TOKEN"));
            if (shouldUseNativeSdk(host, token)) {
                nativeDeleteDoc(host, collection, docId);
                return JSONObject.NULL;
            }
            restDeleteDoc(host, projectId, collection, docId, token);
            return JSONObject.NULL;
        }
        if ("list_docs".equals(method)) {
            String projectId = args.optString(0, "");
            String collection = args.optString(1, "");
            int limit = args.length() > 2 && !args.isNull(2) ? Math.max(1, args.optInt(2, 100)) : 100;
            String token = optNonEmpty(args, 3, host.getClientEnv("FIRESTORE_AUTH_TOKEN"));
            if (shouldUseNativeSdk(host, token)) {
                return nativeListDocs(host, collection, limit);
            }
            return restListDocs(host, projectId, collection, limit, token);
        }
        if ("query_eq".equals(method)) {
            String projectId = args.optString(0, "");
            String collection = args.optString(1, "");
            String field = args.optString(2, "");
            Object value = args.length() > 3 ? args.opt(3) : JSONObject.NULL;
            int limit = args.length() > 4 && !args.isNull(4) ? Math.max(1, args.optInt(4, 100)) : 100;
            String token = optNonEmpty(args, 5, host.getClientEnv("FIRESTORE_AUTH_TOKEN"));
            if (shouldUseNativeSdk(host, token)) {
                return nativeQueryEq(host, collection, field, value, limit);
            }
            return restQueryEq(host, projectId, collection, field, value, limit, token);
        }
        throw new IllegalArgumentException("Unsupported method on aion/firestore: " + method);
    }

    private static String optNonEmpty(JSONArray args, int index, String fallback) {
        if (args.length() > index && !args.isNull(index)) {
            String val = args.optString(index, "").trim();
            if (!val.isEmpty()) return val;
        }
        return fallback != null ? fallback.trim() : "";
    }

    private static boolean shouldUseNativeSdk(AionExtHost host, String token) {
        if (token != null && !token.isEmpty()) return false;
        String customUrl = host.getClientEnv("FIRESTORE_API_URL");
        if (customUrl != null && !customUrl.trim().isEmpty()) return false;
        try {
            return !FirebaseApp.getApps(host.getActivity()).isEmpty();
        } catch (Throwable ignored) {
            return false;
        }
    }

    private static FirebaseFirestore getFirestore(AionExtHost host) {
        String dbId = host.getClientEnv("FIRESTORE_DATABASE_ID");
        if (dbId != null && !dbId.trim().isEmpty() && !"(default)".equals(dbId.trim())) {
            return FirebaseFirestore.getInstance(FirebaseApp.getInstance(), dbId.trim());
        }
        return FirebaseFirestore.getInstance();
    }

    private static Exception mapFirestoreException(Throwable err) {
        Throwable cause = err instanceof ExecutionException && err.getCause() != null ? err.getCause() : err;
        if (cause instanceof FirebaseFirestoreException) {
            FirebaseFirestoreException.Code code = ((FirebaseFirestoreException) cause).getCode();
            if (code == FirebaseFirestoreException.Code.NOT_FOUND) {
                return new RuntimeException("not_found: " + cause.getMessage(), cause);
            }
            if (code == FirebaseFirestoreException.Code.PERMISSION_DENIED || code == FirebaseFirestoreException.Code.UNAUTHENTICATED) {
                return new RuntimeException("unauthorized: " + cause.getMessage(), cause);
            }
            if (code == FirebaseFirestoreException.Code.INVALID_ARGUMENT) {
                return new RuntimeException("invalid_argument: " + cause.getMessage(), cause);
            }
        }
        return new RuntimeException("network_error: " + cause.getMessage(), cause);
    }

    private static Object jsonValueToJava(Object val) throws JSONException {
        if (val == null || val == JSONObject.NULL) return null;
        if (val instanceof JSONObject) {
            JSONObject obj = (JSONObject) val;
            Map<String, Object> out = new HashMap<>();
            Iterator<String> keys = obj.keys();
            while (keys.hasNext()) {
                String k = keys.next();
                out.put(k, jsonValueToJava(obj.get(k)));
            }
            return out;
        }
        if (val instanceof JSONArray) {
            JSONArray arr = (JSONArray) val;
            List<Object> list = new ArrayList<>();
            for (int i = 0; i < arr.length(); i++) {
                list.add(jsonValueToJava(arr.get(i)));
            }
            return list;
        }
        return val;
    }

    private static Map<String, Object> jsonObjectToDocMap(JSONObject obj) throws JSONException {
        Map<String, Object> out = new HashMap<>();
        Iterator<String> keys = obj.keys();
        while (keys.hasNext()) {
            String k = keys.next();
            if ("_id".equals(k)) continue;
            out.put(k, jsonValueToJava(obj.get(k)));
        }
        return out;
    }

    private static Object javaValueToJson(Object val) throws JSONException {
        if (val == null) return JSONObject.NULL;
        if (val instanceof Map<?, ?>) {
            JSONObject obj = new JSONObject();
            for (Map.Entry<?, ?> entry : ((Map<?, ?>) val).entrySet()) {
                obj.put(String.valueOf(entry.getKey()), javaValueToJson(entry.getValue()));
            }
            return obj;
        }
        if (val instanceof List<?>) {
            JSONArray arr = new JSONArray();
            for (Object item : (List<?>) val) {
                arr.put(javaValueToJson(item));
            }
            return arr;
        }
        return val;
    }

    private static JSONObject snapshotToJson(DocumentSnapshot snap) throws JSONException {
        JSONObject obj = new JSONObject();
        obj.put("_id", snap.getId());
        Map<String, Object> data = snap.getData();
        if (data != null) {
            for (Map.Entry<String, Object> entry : data.entrySet()) {
                obj.put(entry.getKey(), javaValueToJson(entry.getValue()));
            }
        }
        return obj;
    }

    private static JSONObject nativeGetDoc(AionExtHost host, String collection, String docId) throws Exception {
        try {
            DocumentSnapshot snap = Tasks.await(getFirestore(host).collection(collection).document(docId).get());
            if (!snap.exists()) {
                throw new RuntimeException("not_found: Document does not exist");
            }
            return snapshotToJson(snap);
        } catch (ExecutionException e) {
            throw mapFirestoreException(e);
        }
    }

    private static JSONObject nativeSetDoc(AionExtHost host, String collection, String docId, JSONObject data) throws Exception {
        try {
            DocumentReference ref = getFirestore(host).collection(collection).document(docId);
            Tasks.await(ref.set(jsonObjectToDocMap(data)));
            DocumentSnapshot snap = Tasks.await(ref.get());
            return snapshotToJson(snap);
        } catch (ExecutionException e) {
            throw mapFirestoreException(e);
        }
    }

    private static JSONObject nativeAddDoc(AionExtHost host, String collection, JSONObject data) throws Exception {
        try {
            CollectionReference col = getFirestore(host).collection(collection);
            DocumentReference ref = Tasks.await(col.add(jsonObjectToDocMap(data)));
            DocumentSnapshot snap = Tasks.await(ref.get());
            return snapshotToJson(snap);
        } catch (ExecutionException e) {
            throw mapFirestoreException(e);
        }
    }

    private static JSONObject nativeUpdateDoc(AionExtHost host, String collection, String docId, JSONObject data) throws Exception {
        Map<String, Object> updates = jsonObjectToDocMap(data);
        if (updates.isEmpty()) {
            throw new IllegalArgumentException("invalid_argument: update_doc requires at least one non-_id field");
        }
        try {
            DocumentReference ref = getFirestore(host).collection(collection).document(docId);
            Tasks.await(ref.update(updates));
            DocumentSnapshot snap = Tasks.await(ref.get());
            return snapshotToJson(snap);
        } catch (ExecutionException e) {
            throw mapFirestoreException(e);
        }
    }

    private static void nativeDeleteDoc(AionExtHost host, String collection, String docId) throws Exception {
        try {
            Tasks.await(getFirestore(host).collection(collection).document(docId).delete());
        } catch (ExecutionException e) {
            throw mapFirestoreException(e);
        }
    }

    private static JSONArray nativeListDocs(AionExtHost host, String collection, int limit) throws Exception {
        try {
            QuerySnapshot qs = Tasks.await(getFirestore(host).collection(collection).limit(limit).get());
            JSONArray out = new JSONArray();
            for (DocumentSnapshot snap : qs.getDocuments()) {
                out.put(snapshotToJson(snap));
            }
            return out;
        } catch (ExecutionException e) {
            throw mapFirestoreException(e);
        }
    }

    private static JSONArray nativeQueryEq(AionExtHost host, String collection, String field, Object value, int limit) throws Exception {
        try {
            Object javaVal = jsonValueToJava(value);
            QuerySnapshot qs = Tasks.await(
                getFirestore(host).collection(collection).whereEqualTo(field, javaVal).limit(limit).get()
            );
            JSONArray out = new JSONArray();
            for (DocumentSnapshot snap : qs.getDocuments()) {
                out.put(snapshotToJson(snap));
            }
            return out;
        } catch (ExecutionException e) {
            throw mapFirestoreException(e);
        }
    }

    // ---- Firestore REST API v1 Fallback ----

    private static String baseUrl(AionExtHost host) {
        String custom = host.getClientEnv("FIRESTORE_API_URL");
        String url = (custom != null && !custom.trim().isEmpty()) ? custom.trim() : DEFAULT_BASE_URL;
        while (url.endsWith("/")) url = url.substring(0, url.length() - 1);
        return url;
    }

    private static String dbId(AionExtHost host) {
        String custom = host.getClientEnv("FIRESTORE_DATABASE_ID");
        return (custom != null && !custom.trim().isEmpty()) ? custom.trim() : "(default)";
    }

    private static String encodePath(String path) throws Exception {
        StringBuilder sb = new StringBuilder();
        for (String seg : path.split("/")) {
            if (seg.isEmpty()) continue;
            if (sb.length() > 0) sb.append("/");
            sb.append(URLEncoder.encode(seg, "UTF-8").replace("+", "%20"));
        }
        return sb.toString();
    }

    private static String docsRoot(AionExtHost host, String projectId) throws Exception {
        return baseUrl(host)
            + "/projects/" + URLEncoder.encode(projectId, "UTF-8")
            + "/databases/" + URLEncoder.encode(dbId(host), "UTF-8")
            + "/documents";
    }

    private static String collectionUrl(AionExtHost host, String projectId, String collection) throws Exception {
        String root = docsRoot(host, projectId);
        String col = encodePath(collection);
        return col.isEmpty() ? root : root + "/" + col;
    }

    private static String docUrl(AionExtHost host, String projectId, String collection, String docId) throws Exception {
        return collectionUrl(host, projectId, collection) + "/" + URLEncoder.encode(docId, "UTF-8").replace("+", "%20");
    }

    private static JSONObject jsonToFsValue(Object val) throws JSONException {
        JSONObject out = new JSONObject();
        if (val == null || val == JSONObject.NULL) {
            out.put("nullValue", JSONObject.NULL);
            return out;
        }
        if (val instanceof Boolean) {
            out.put("booleanValue", val);
            return out;
        }
        if (val instanceof Integer || val instanceof Long) {
            out.put("integerValue", String.valueOf(val));
            return out;
        }
        if (val instanceof Number) {
            double d = ((Number) val).doubleValue();
            if (d == Math.rint(d) && !Double.isInfinite(d) && Math.abs(d) <= Long.MAX_VALUE) {
                out.put("integerValue", String.valueOf((long) d));
            } else {
                out.put("doubleValue", d);
            }
            return out;
        }
        if (val instanceof String) {
            out.put("stringValue", val);
            return out;
        }
        if (val instanceof JSONArray) {
            JSONArray src = (JSONArray) val;
            JSONArray values = new JSONArray();
            for (int i = 0; i < src.length(); i++) {
                values.put(jsonToFsValue(src.get(i)));
            }
            JSONObject arrayVal = new JSONObject();
            arrayVal.put("values", values);
            out.put("arrayValue", arrayVal);
            return out;
        }
        if (val instanceof JSONObject) {
            JSONObject mapVal = new JSONObject();
            mapVal.put("fields", mapToFsFields((JSONObject) val, false));
            out.put("mapValue", mapVal);
            return out;
        }
        out.put("stringValue", String.valueOf(val));
        return out;
    }

    private static JSONObject mapToFsFields(JSONObject obj, boolean stripId) throws JSONException {
        JSONObject fields = new JSONObject();
        Iterator<String> keys = obj.keys();
        while (keys.hasNext()) {
            String k = keys.next();
            if (stripId && "_id".equals(k)) continue;
            fields.put(k, jsonToFsValue(obj.get(k)));
        }
        return fields;
    }

    private static Object fsValueToJson(JSONObject val) throws JSONException {
        if (val == null) return JSONObject.NULL;
        if (val.has("nullValue")) return JSONObject.NULL;
        if (val.has("booleanValue")) return val.getBoolean("booleanValue");
        if (val.has("integerValue")) {
            String s = val.optString("integerValue", "0");
            try {
                return Long.parseLong(s);
            } catch (NumberFormatException ignored) {
                return s;
            }
        }
        if (val.has("doubleValue")) return val.getDouble("doubleValue");
        if (val.has("stringValue")) return val.getString("stringValue");
        if (val.has("timestampValue")) return val.getString("timestampValue");
        if (val.has("referenceValue")) return val.getString("referenceValue");
        if (val.has("bytesValue")) return val.getString("bytesValue");
        if (val.has("arrayValue")) {
            JSONArray out = new JSONArray();
            JSONObject arrObj = val.optJSONObject("arrayValue");
            JSONArray values = arrObj != null ? arrObj.optJSONArray("values") : null;
            if (values != null) {
                for (int i = 0; i < values.length(); i++) {
                    out.put(fsValueToJson(values.optJSONObject(i)));
                }
            }
            return out;
        }
        if (val.has("mapValue")) {
            JSONObject out = new JSONObject();
            JSONObject mapObj = val.optJSONObject("mapValue");
            JSONObject fields = mapObj != null ? mapObj.optJSONObject("fields") : null;
            if (fields != null) {
                Iterator<String> keys = fields.keys();
                while (keys.hasNext()) {
                    String k = keys.next();
                    out.put(k, fsValueToJson(fields.optJSONObject(k)));
                }
            }
            return out;
        }
        return JSONObject.NULL;
    }

    private static JSONObject fsDocToJson(JSONObject doc) throws JSONException {
        JSONObject out = new JSONObject();
        String name = doc.optString("name", "");
        if (!name.isEmpty()) {
            int slash = name.lastIndexOf('/');
            out.put("_id", slash >= 0 ? name.substring(slash + 1) : name);
        }
        JSONObject fields = doc.optJSONObject("fields");
        if (fields != null) {
            Iterator<String> keys = fields.keys();
            while (keys.hasNext()) {
                String k = keys.next();
                out.put(k, fsValueToJson(fields.optJSONObject(k)));
            }
        }
        return out;
    }

    private static String httpRequest(String urlStr, String method, String token, String body) throws Exception {
        HttpURLConnection conn = (HttpURLConnection) new URL(urlStr).openConnection();
        if ("PATCH".equals(method)) {
            conn.setRequestMethod("POST");
            conn.setRequestProperty("X-HTTP-Method-Override", "PATCH");
        } else {
            conn.setRequestMethod(method);
        }
        conn.setConnectTimeout(15000);
        conn.setReadTimeout(20000);
        if (token != null && !token.isEmpty()) {
            conn.setRequestProperty("Authorization", token.startsWith("Bearer ") ? token : "Bearer " + token);
        }
        if (body != null) {
            conn.setDoOutput(true);
            conn.setRequestProperty("Content-Type", "application/json; charset=UTF-8");
            try (OutputStream os = conn.getOutputStream()) {
                os.write(body.getBytes(StandardCharsets.UTF_8));
            }
        }

        int status = conn.getResponseCode();
        InputStream stream = status >= 200 && status < 300 ? conn.getInputStream() : conn.getErrorStream();
        StringBuilder sb = new StringBuilder();
        if (stream != null) {
            try (BufferedReader br = new BufferedReader(new InputStreamReader(stream, StandardCharsets.UTF_8))) {
                String line;
                while ((line = br.readLine()) != null) sb.append(line);
            }
        }
        String respText = sb.toString();
        if (status < 200 || status >= 300) {
            String errCode = "network_error";
            if (status == 404) errCode = "not_found";
            else if (status == 401 || status == 403) errCode = "unauthorized";
            else if (status == 400) errCode = "invalid_argument";
            throw new RuntimeException(errCode + ": " + respText);
        }
        return respText.isEmpty() ? "{}" : respText;
    }

    private static JSONObject restGetDoc(AionExtHost host, String projectId, String collection, String docId, String token) throws Exception {
        String raw = httpRequest(docUrl(host, projectId, collection, docId), "GET", token, null);
        return fsDocToJson(new JSONObject(raw));
    }

    private static JSONObject restSetDoc(AionExtHost host, String projectId, String collection, String docId, JSONObject data, String token) throws Exception {
        JSONObject payload = new JSONObject();
        payload.put("fields", mapToFsFields(data, true));
        String raw = httpRequest(docUrl(host, projectId, collection, docId), "PATCH", token, payload.toString());
        return fsDocToJson(new JSONObject(raw));
    }

    private static JSONObject restAddDoc(AionExtHost host, String projectId, String collection, JSONObject data, String token) throws Exception {
        JSONObject payload = new JSONObject();
        payload.put("fields", mapToFsFields(data, true));
        String raw = httpRequest(collectionUrl(host, projectId, collection), "POST", token, payload.toString());
        return fsDocToJson(new JSONObject(raw));
    }

    private static JSONObject restUpdateDoc(AionExtHost host, String projectId, String collection, String docId, JSONObject data, String token) throws Exception {
        StringBuilder mask = new StringBuilder();
        Iterator<String> keys = data.keys();
        while (keys.hasNext()) {
            String k = keys.next();
            if ("_id".equals(k)) continue;
            if (mask.length() > 0) mask.append("&");
            mask.append("updateMask.fieldPaths=").append(URLEncoder.encode(k, "UTF-8"));
        }
        if (mask.length() == 0) {
            throw new IllegalArgumentException("invalid_argument: update_doc requires at least one non-_id field");
        }
        JSONObject payload = new JSONObject();
        payload.put("fields", mapToFsFields(data, true));
        String url = docUrl(host, projectId, collection, docId) + "?" + mask;
        String raw = httpRequest(url, "PATCH", token, payload.toString());
        return fsDocToJson(new JSONObject(raw));
    }

    private static void restDeleteDoc(AionExtHost host, String projectId, String collection, String docId, String token) throws Exception {
        httpRequest(docUrl(host, projectId, collection, docId), "DELETE", token, null);
    }

    private static JSONArray restListDocs(AionExtHost host, String projectId, String collection, int limit, String token) throws Exception {
        String url = collectionUrl(host, projectId, collection) + "?pageSize=" + limit;
        String raw = httpRequest(url, "GET", token, null);
        JSONObject body = new JSONObject(raw);
        JSONArray docs = body.optJSONArray("documents");
        JSONArray out = new JSONArray();
        if (docs != null) {
            for (int i = 0; i < docs.length(); i++) {
                out.put(fsDocToJson(docs.getJSONObject(i)));
            }
        }
        return out;
    }

    private static JSONArray restQueryEq(AionExtHost host, String projectId, String collection, String field, Object value, int limit, String token) throws Exception {
        List<String> segs = new ArrayList<>();
        for (String s : collection.split("/")) {
            if (!s.isEmpty()) segs.add(s);
        }
        if (segs.isEmpty()) {
            throw new IllegalArgumentException("invalid_argument: collection is required");
        }
        String collectionId = segs.get(segs.size() - 1);
        StringBuilder parent = new StringBuilder(docsRoot(host, projectId));
        for (int i = 0; i < segs.size() - 1; i++) {
            parent.append("/").append(URLEncoder.encode(segs.get(i), "UTF-8").replace("+", "%20"));
        }
        String url = parent + ":runQuery";

        JSONObject payload = new JSONObject();
        JSONObject sq = new JSONObject();
        JSONArray from = new JSONArray();
        from.put(new JSONObject().put("collectionId", collectionId));
        sq.put("from", from);
        JSONObject filter = new JSONObject();
        JSONObject ff = new JSONObject();
        ff.put("field", new JSONObject().put("fieldPath", field));
        ff.put("op", "EQUAL");
        ff.put("value", jsonToFsValue(value));
        filter.put("fieldFilter", ff);
        sq.put("where", filter);
        sq.put("limit", limit);
        payload.put("structuredQuery", sq);

        String raw = httpRequest(url, "POST", token, payload.toString());
        JSONArray rows = new JSONArray(raw);
        JSONArray out = new JSONArray();
        for (int i = 0; i < rows.length(); i++) {
            JSONObject row = rows.optJSONObject(i);
            JSONObject doc = row != null ? row.optJSONObject("document") : null;
            if (doc != null) {
                out.put(fsDocToJson(doc));
            }
        }
        return out;
    }
}
