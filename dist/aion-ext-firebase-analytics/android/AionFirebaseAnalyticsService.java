package dev.aion.ext.firebase;

import android.content.Context;
import android.os.Bundle;
import com.google.firebase.FirebaseApp;
import com.google.firebase.analytics.FirebaseAnalytics;
import dev.aion.ext.AionExtHost;
import java.util.Iterator;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Native Android Firebase Analytics client service for `aion/firebase-analytics@1.0.0`.
 * Uses Firebase Android SDK (`FirebaseAnalytics`) when initialized via `google-services.json`,
 * falling back to a safe no-op returning `true` when Firebase is not configured.
 */
public final class AionFirebaseAnalyticsService {
    private static volatile boolean collectionEnabled = true;

    private AionFirebaseAnalyticsService() {}

    public static Object invoke(AionExtHost host, String method, JSONArray args) throws Exception {
        Context ctx = host != null && host.getActivity() != null
                ? host.getActivity().getApplicationContext()
                : null;
        FirebaseAnalytics analytics = obtainAnalytics(ctx);

        switch (method) {
            case "init": {
                JSONObject cfg = args != null ? args.optJSONObject(0) : null;
                if (cfg != null) {
                    if (cfg.has("collection_enabled")) {
                        collectionEnabled = cfg.optBoolean("collection_enabled", true);
                    }
                    if (analytics != null) {
                        analytics.setAnalyticsCollectionEnabled(collectionEnabled);
                        String uid = cfg.optString("user_id", "").trim();
                        if (!uid.isEmpty()) {
                            analytics.setUserId(uid);
                        }
                    }
                } else if (analytics != null) {
                    analytics.setAnalyticsCollectionEnabled(collectionEnabled);
                }
                return Boolean.TRUE;
            }
            case "log_event": {
                String rawName = reqStr(args, 0, "invalid_argument");
                String eventName = sanitizeName(rawName, 40);
                if (eventName.isEmpty()) {
                    throw new RuntimeException("invalid_argument");
                }
                if (!collectionEnabled || analytics == null) {
                    return Boolean.TRUE;
                }
                JSONObject params = args != null ? args.optJSONObject(1) : null;
                Bundle bundle = jsonToBundle(params);
                analytics.logEvent(eventName, bundle);
                return Boolean.TRUE;
            }
            case "log_screen_view": {
                String screenName = reqStr(args, 0, "invalid_argument");
                String screenClass = args != null ? args.optString(1, "").trim() : "";
                if (screenClass.isEmpty()) {
                    screenClass = screenName;
                }
                if (!collectionEnabled || analytics == null) {
                    return Boolean.TRUE;
                }
                Bundle bundle = new Bundle();
                bundle.putString(FirebaseAnalytics.Param.SCREEN_NAME, truncate(screenName, 100));
                bundle.putString(FirebaseAnalytics.Param.SCREEN_CLASS, truncate(screenClass, 100));
                analytics.logEvent(FirebaseAnalytics.Event.SCREEN_VIEW, bundle);
                return Boolean.TRUE;
            }
            case "set_user_id": {
                String uid = args != null ? args.optString(0, "").trim() : "";
                if (analytics != null) {
                    analytics.setUserId(uid.isEmpty() ? null : uid);
                }
                return Boolean.TRUE;
            }
            case "set_user_property": {
                String rawName = reqStr(args, 0, "invalid_argument");
                String propName = sanitizeName(rawName, 24);
                if (propName.isEmpty()) {
                    throw new RuntimeException("invalid_argument");
                }
                String value = args != null ? args.optString(1, "") : "";
                if (analytics != null) {
                    analytics.setUserProperty(propName, value.isEmpty() ? null : truncate(value, 36));
                }
                return Boolean.TRUE;
            }
            case "set_collection_enabled": {
                boolean enabled = parseBool(args != null && args.length() > 0 ? args.opt(0) : null, true);
                collectionEnabled = enabled;
                if (analytics != null) {
                    analytics.setAnalyticsCollectionEnabled(enabled);
                }
                return Boolean.TRUE;
            }
            default:
                throw new RuntimeException("unsupported client method `" + method + "`");
        }
    }

    private static FirebaseAnalytics obtainAnalytics(Context ctx) {
        if (ctx == null) return null;
        try {
            if (FirebaseApp.getApps(ctx).isEmpty()) {
                if (FirebaseApp.initializeApp(ctx) == null) {
                    return null;
                }
            }
            return FirebaseAnalytics.getInstance(ctx);
        } catch (Exception ignored) {
            return null;
        }
    }

    private static Bundle jsonToBundle(JSONObject obj) {
        Bundle bundle = new Bundle();
        if (obj == null) return bundle;
        Iterator<String> keys = obj.keys();
        while (keys.hasNext()) {
            String rawKey = keys.next();
            String key = sanitizeName(rawKey, 40);
            if (key.isEmpty()) continue;
            Object val = obj.opt(rawKey);
            if (val == null || val == JSONObject.NULL) continue;
            if (val instanceof Integer) {
                bundle.putLong(key, ((Integer) val).longValue());
            } else if (val instanceof Long) {
                bundle.putLong(key, (Long) val);
            } else if (val instanceof Double || val instanceof Float) {
                bundle.putDouble(key, ((Number) val).doubleValue());
            } else if (val instanceof Boolean) {
                bundle.putString(key, ((Boolean) val) ? "true" : "false");
            } else {
                bundle.putString(key, truncate(String.valueOf(val), 100));
            }
        }
        return bundle;
    }

    private static String reqStr(JSONArray args, int idx, String errCode) {
        String s = args != null && args.length() > idx ? args.optString(idx, "").trim() : "";
        if (s.isEmpty()) {
            throw new RuntimeException(errCode);
        }
        return s;
    }

    private static String sanitizeName(String raw, int maxLen) {
        if (raw == null) return "";
        String cleaned = raw.trim().replaceAll("[^a-zA-Z0-9_]", "_");
        return truncate(cleaned, maxLen);
    }

    private static String truncate(String s, int maxLen) {
        if (s == null) return "";
        return s.length() <= maxLen ? s : s.substring(0, maxLen);
    }

    private static boolean parseBool(Object val, boolean fallback) {
        if (val instanceof Boolean) return (Boolean) val;
        if (val instanceof Number) return ((Number) val).intValue() != 0;
        if (val instanceof String) {
            String s = ((String) val).trim().toLowerCase();
            if ("true".equals(s) || "1".equals(s)) return true;
            if ("false".equals(s) || "0".equals(s)) return false;
        }
        return fallback;
    }
}
