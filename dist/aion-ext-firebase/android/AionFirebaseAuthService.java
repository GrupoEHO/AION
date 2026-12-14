package dev.aion.ext.firebase;

import android.content.Context;
import com.google.android.gms.tasks.Tasks;
import com.google.firebase.FirebaseApp;
import com.google.firebase.auth.AuthResult;
import com.google.firebase.auth.FirebaseAuth;
import com.google.firebase.auth.FirebaseAuthException;
import com.google.firebase.auth.FirebaseUser;
import com.google.firebase.auth.GetTokenResult;
import dev.aion.ext.AionExtHost;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Native Android Firebase Auth client service for `aion/firebase-auth@2.1.0`.
 * Uses Firebase Android SDK (`FirebaseAuth`) when initialized via `google-services.json`,
 * with Firebase Identity Toolkit / SecureToken REST support for token-scoped calls.
 */
public final class AionFirebaseAuthService {
    private static final String DEFAULT_ITK = "https://identitytoolkit.googleapis.com/v1";
    private static final String DEFAULT_SEC = "https://securetoken.googleapis.com/v1";

    private AionFirebaseAuthService() {}

    public static Object invoke(AionExtHost host, String method, JSONArray args) throws Exception {
        Context ctx = host != null && host.getActivity() != null ? host.getActivity().getApplicationContext() : null;
        boolean hasFirebaseApp = ctx != null && !FirebaseApp.getApps(ctx).isEmpty();
        if (ctx != null && !hasFirebaseApp) {
            try {
                if (FirebaseApp.initializeApp(ctx) != null) {
                    hasFirebaseApp = true;
                }
            } catch (Exception ignored) {
            }
        }

        switch (method) {
            case "sign_in_email": {
                String email = reqStr(args, 0, "invalid_email");
                String password = reqStr(args, 1, "invalid_credentials");
                String apiKey = optApiKey(host, args, 2);
                if (hasFirebaseApp) {
                    try {
                        FirebaseAuth auth = FirebaseAuth.getInstance();
                        AuthResult res = Tasks.await(auth.signInWithEmailAndPassword(email, password));
                        return sessionFromUser(res.getUser(), email);
                    } catch (Exception ex) {
                        if (apiKey.isEmpty()) {
                            throw new RuntimeException(mapSdkError(ex));
                        }
                    }
                }
                if (apiKey.isEmpty()) throw new RuntimeException("unauthorized");
                JSONObject body = new JSONObject();
                body.put("email", email);
                body.put("password", password);
                body.put("returnSecureToken", true);
                JSONObject res = postJson(itkBase(host) + "/accounts:signInWithPassword?key=" + urlEnc(apiKey), body);
                return sessionFromRest(res, email);
            }
            case "sign_up_email": {
                String email = reqStr(args, 0, "invalid_email");
                String password = reqStr(args, 1, "weak_password");
                String apiKey = optApiKey(host, args, 2);
                if (hasFirebaseApp) {
                    try {
                        FirebaseAuth auth = FirebaseAuth.getInstance();
                        AuthResult res = Tasks.await(auth.createUserWithEmailAndPassword(email, password));
                        return sessionFromUser(res.getUser(), email);
                    } catch (Exception ex) {
                        if (apiKey.isEmpty()) {
                            throw new RuntimeException(mapSdkError(ex));
                        }
                    }
                }
                if (apiKey.isEmpty()) throw new RuntimeException("unauthorized");
                JSONObject body = new JSONObject();
                body.put("email", email);
                body.put("password", password);
                body.put("returnSecureToken", true);
                JSONObject res = postJson(itkBase(host) + "/accounts:signUp?key=" + urlEnc(apiKey), body);
                return sessionFromRest(res, email);
            }
            case "refresh_token": {
                String refreshToken = reqStr(args, 0, "invalid_token");
                String apiKey = optApiKey(host, args, 1);
                if (hasFirebaseApp) {
                    com.google.firebase.auth.FirebaseUser curUser = FirebaseAuth.getInstance().getCurrentUser();
                    if (curUser != null) {
                        try {
                            return sessionFromUser(curUser, curUser.getEmail() != null ? curUser.getEmail() : "");
                        } catch (Exception ignored) {}
                    }
                }
                if (apiKey.isEmpty() || "__sdk_session__".equals(refreshToken)) {
                    throw new RuntimeException("invalid_token");
                }
                JSONObject body = new JSONObject();
                body.put("grant_type", "refresh_token");
                body.put("refresh_token", refreshToken);
                JSONObject res = postJson(secBase(host) + "/token?key=" + urlEnc(apiKey), body);
                JSONObject out = new JSONObject();
                out.put("uid", res.optString("user_id", ""));
                out.put("email", "");
                out.put("id_token", res.optString("id_token", ""));
                out.put("refresh_token", res.optString("refresh_token", refreshToken));
                out.put("expires_in", parseIntSafe(res.opt("expires_in"), 3600));
                return out;
            }
            case "send_password_reset": {
                String email = reqStr(args, 0, "invalid_email");
                String apiKey = optApiKey(host, args, 1);
                if (hasFirebaseApp) {
                    try {
                        Tasks.await(FirebaseAuth.getInstance().sendPasswordResetEmail(email));
                        return JSONObject.NULL;
                    } catch (Exception ex) {
                        if (apiKey.isEmpty()) throw new RuntimeException(mapSdkError(ex));
                    }
                }
                if (apiKey.isEmpty()) throw new RuntimeException("unauthorized");
                JSONObject body = new JSONObject();
                body.put("requestType", "PASSWORD_RESET");
                body.put("email", email);
                postJson(itkBase(host) + "/accounts:sendOobCode?key=" + urlEnc(apiKey), body);
                return JSONObject.NULL;
            }
            case "get_user": {
                String idToken = reqStr(args, 0, "invalid_token");
                String apiKey = reqApiKey(host, args, 1);
                JSONObject body = new JSONObject();
                body.put("idToken", idToken);
                JSONObject res = postJson(itkBase(host) + "/accounts:lookup?key=" + urlEnc(apiKey), body);
                JSONArray users = res.optJSONArray("users");
                if (users == null || users.length() == 0) throw new RuntimeException("user_not_found");
                JSONObject u = users.getJSONObject(0);
                JSONObject out = new JSONObject();
                out.put("uid", u.optString("localId", ""));
                out.put("email", u.optString("email", ""));
                out.put("display_name", u.optString("displayName", ""));
                out.put("photo_url", u.optString("photoUrl", ""));
                out.put("verified", u.optBoolean("emailVerified", false));
                return out;
            }
            case "update_profile": {
                String idToken = reqStr(args, 0, "invalid_token");
                String displayName = args != null ? args.optString(1, "") : "";
                String photoUrl = args != null ? args.optString(2, "") : "";
                String apiKey = reqApiKey(host, args, 3);
                JSONObject body = new JSONObject();
                body.put("idToken", idToken);
                body.put("displayName", displayName);
                body.put("photoUrl", photoUrl);
                body.put("returnSecureToken", false);
                JSONObject res = postJson(itkBase(host) + "/accounts:update?key=" + urlEnc(apiKey), body);
                JSONObject out = new JSONObject();
                out.put("uid", res.optString("localId", ""));
                out.put("email", res.optString("email", ""));
                out.put("display_name", res.optString("displayName", displayName));
                out.put("photo_url", res.optString("photoUrl", photoUrl));
                out.put("verified", res.optBoolean("emailVerified", false));
                return out;
            }
            case "delete_account": {
                String idToken = reqStr(args, 0, "invalid_token");
                String apiKey = reqApiKey(host, args, 1);
                JSONObject body = new JSONObject();
                body.put("idToken", idToken);
                postJson(itkBase(host) + "/accounts:delete?key=" + urlEnc(apiKey), body);
                return JSONObject.NULL;
            }
            default:
                throw new RuntimeException("unsupported client method `" + method + "`");
        }
    }

    private static JSONObject sessionFromUser(FirebaseUser user, String fallbackEmail) throws Exception {
        if (user == null) throw new RuntimeException("invalid_credentials");
        GetTokenResult tokRes = Tasks.await(user.getIdToken(false));
        JSONObject out = new JSONObject();
        out.put("uid", user.getUid());
        out.put("email", user.getEmail() != null ? user.getEmail() : fallbackEmail);
        out.put("id_token", tokRes != null && tokRes.getToken() != null ? tokRes.getToken() : "");
        out.put("refresh_token", "__sdk_session__");
        out.put("expires_in", 3600);
        return out;
    }

    private static JSONObject sessionFromRest(JSONObject res, String fallbackEmail) throws Exception {
        JSONObject out = new JSONObject();
        out.put("uid", res.optString("localId", ""));
        out.put("email", res.optString("email", fallbackEmail));
        out.put("id_token", res.optString("idToken", ""));
        out.put("refresh_token", res.optString("refreshToken", ""));
        out.put("expires_in", parseIntSafe(res.opt("expiresIn"), 3600));
        return out;
    }

    private static String mapSdkError(Exception ex) {
        Throwable cur = ex;
        while (cur != null) {
            if (cur instanceof FirebaseAuthException) {
                String code = ((FirebaseAuthException) cur).getErrorCode();
                if ("ERROR_USER_NOT_FOUND".equals(code)) return "user_not_found";
                if ("ERROR_WRONG_PASSWORD".equals(code) || "ERROR_INVALID_CREDENTIAL".equals(code) || "ERROR_USER_DISABLED".equals(code)) return "invalid_credentials";
                if ("ERROR_EMAIL_ALREADY_IN_USE".equals(code)) return "email_exists";
                if ("ERROR_WEAK_PASSWORD".equals(code)) return "weak_password";
                if ("ERROR_INVALID_EMAIL".equals(code)) return "invalid_email";
                if ("ERROR_USER_TOKEN_EXPIRED".equals(code)) return "expired_token";
                if ("ERROR_INVALID_USER_TOKEN".equals(code)) return "invalid_token";
            }
            cur = cur.getCause();
        }
        return "network_error";
    }

    private static String mapRestError(String bodyStr) {
        try {
            JSONObject v = new JSONObject(bodyStr);
            String msg = v.optJSONObject("error") != null ? v.optJSONObject("error").optString("message", "") : "";
            String code = msg.split(":")[0].trim();
            switch (code) {
                case "EMAIL_NOT_FOUND":
                case "USER_NOT_FOUND":
                    return "user_not_found";
                case "INVALID_PASSWORD":
                case "INVALID_LOGIN_CREDENTIALS":
                case "USER_DISABLED":
                    return "invalid_credentials";
                case "EMAIL_EXISTS":
                    return "email_exists";
                case "WEAK_PASSWORD":
                    return "weak_password";
                case "INVALID_EMAIL":
                    return "invalid_email";
                case "TOKEN_EXPIRED":
                    return "expired_token";
                case "INVALID_ID_TOKEN":
                case "INVALID_REFRESH_TOKEN":
                case "INVALID_GRANT_TYPE":
                    return "invalid_token";
                default:
                    return "network_error";
            }
        } catch (Exception ignored) {
            return "network_error";
        }
    }

    private static JSONObject postJson(String urlStr, JSONObject payload) throws Exception {
        URL url = new URL(urlStr);
        HttpURLConnection conn = (HttpURLConnection) url.openConnection();
        conn.setRequestMethod("POST");
        conn.setConnectTimeout(15000);
        conn.setReadTimeout(15000);
        conn.setRequestProperty("Content-Type", "application/json");
        conn.setDoOutput(true);
        try (OutputStream os = conn.getOutputStream()) {
            os.write(payload.toString().getBytes(StandardCharsets.UTF_8));
        }
        int status = conn.getResponseCode();
        InputStream is = status >= 400 ? conn.getErrorStream() : conn.getInputStream();
        String respText = readAll(is);
        if (status < 200 || status >= 300) {
            throw new RuntimeException(mapRestError(respText));
        }
        return new JSONObject(respText);
    }

    private static String readAll(InputStream is) throws Exception {
        if (is == null) return "{}";
        ByteArrayOutputStream bos = new ByteArrayOutputStream();
        byte[] buf = new byte[4096];
        int n;
        while ((n = is.read(buf)) != -1) bos.write(buf, 0, n);
        return new String(bos.toByteArray(), StandardCharsets.UTF_8);
    }

    private static String itkBase(AionExtHost host) {
        String v = host != null ? host.getClientEnv("FIREBASE_IDENTITY_TOOLKIT_URL") : null;
        return v != null && !v.trim().isEmpty() ? v.trim().replaceAll("/+$", "") : DEFAULT_ITK;
    }

    private static String secBase(AionExtHost host) {
        String v = host != null ? host.getClientEnv("FIREBASE_SECURETOKEN_URL") : null;
        return v != null && !v.trim().isEmpty() ? v.trim().replaceAll("/+$", "") : DEFAULT_SEC;
    }

    private static String reqStr(JSONArray args, int idx, String errCode) {
        String s = args != null ? args.optString(idx, "").trim() : "";
        if (s.isEmpty()) throw new RuntimeException(errCode);
        return s;
    }

    private static String optApiKey(AionExtHost host, JSONArray args, int idx) {
        String s = args != null ? args.optString(idx, "").trim() : "";
        if (!s.isEmpty()) return s;
        String env = host != null ? host.getClientEnv("FIREBASE_API_KEY") : null;
        return env != null ? env.trim() : "";
    }

    private static String reqApiKey(AionExtHost host, JSONArray args, int idx) {
        String key = optApiKey(host, args, idx);
        if (key.isEmpty()) throw new RuntimeException("unauthorized");
        return key;
    }

    private static String urlEnc(String s) throws Exception {
        return URLEncoder.encode(s, "UTF-8");
    }

    private static int parseIntSafe(Object v, int def) {
        if (v instanceof Number) return ((Number) v).intValue();
        if (v instanceof String) {
            try { return Integer.parseInt((String) v); } catch (Exception ignored) {}
        }
        return def;
    }
}
