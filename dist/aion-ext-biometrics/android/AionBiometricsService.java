package dev.aion.ext.biometrics;

import android.app.Activity;
import android.content.Context;
import android.content.pm.PackageManager;
import android.hardware.biometrics.BiometricManager;
import android.hardware.biometrics.BiometricPrompt;
import android.os.Build;
import android.os.CancellationSignal;
import dev.aion.ext.AionExtHost;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.atomic.AtomicReference;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Native Android biometric authentication service for AION (`aion/biometrics@1.0.0`).
 *
 * Uses Android's framework {@link BiometricPrompt} and {@link BiometricManager}
 * (API 28+), requiring no external Gradle dependencies and working directly with
 * AION's {@link Activity}.
 */
public final class AionBiometricsService {
    private AionBiometricsService() {}

    public static Object invoke(AionExtHost host, String method, JSONArray args) throws Exception {
        if (host == null || host.getActivity() == null) {
            throw new IllegalStateException("system_error: Android Activity is unavailable");
        }
        Activity activity = host.getActivity();
        switch (method) {
            case "is_available":
                return checkAvailability(activity);
            case "authenticate":
                String title = args != null && args.length() > 0 && !args.isNull(0)
                    ? args.optString(0, "Authenticate")
                    : "Authenticate";
                String subtitle = args != null && args.length() > 1 && !args.isNull(1)
                    ? args.optString(1, "")
                    : "";
                String cancelLabel = args != null && args.length() > 2 && !args.isNull(2)
                    ? args.optString(2, "Cancel")
                    : "Cancel";
                if (cancelLabel.trim().isEmpty()) {
                    cancelLabel = "Cancel";
                }
                return authenticate(activity, title, subtitle, cancelLabel);
            default:
                throw new IllegalArgumentException("system_error: unknown biometrics method `" + method + "`");
        }
    }

    private static JSONObject checkAvailability(Context ctx) throws Exception {
        JSONObject out = new JSONObject();
        String biometryType = detectBiometryType(ctx);

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            out.put("available", false);
            out.put("enrolled", false);
            out.put("biometry_type", "none");
            out.put("status_code", "unsupported_os");
            return out;
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            BiometricManager bm = ctx.getSystemService(BiometricManager.class);
            if (bm == null) {
                out.put("available", false);
                out.put("enrolled", false);
                out.put("biometry_type", "none");
                out.put("status_code", "no_hardware");
                return out;
            }
            int code;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                code = bm.canAuthenticate(
                    BiometricManager.Authenticators.BIOMETRIC_STRONG
                        | BiometricManager.Authenticators.BIOMETRIC_WEAK
                );
            } else {
                @SuppressWarnings("deprecation")
                int legacyCode = bm.canAuthenticate();
                code = legacyCode;
            }

            switch (code) {
                case BiometricManager.BIOMETRIC_SUCCESS:
                    out.put("available", true);
                    out.put("enrolled", true);
                    out.put("biometry_type", biometryType.equals("none") ? "biometric" : biometryType);
                    out.put("status_code", "ready");
                    return out;
                case BiometricManager.BIOMETRIC_ERROR_NONE_ENROLLED:
                    out.put("available", false);
                    out.put("enrolled", false);
                    out.put("biometry_type", biometryType);
                    out.put("status_code", "not_enrolled");
                    return out;
                case BiometricManager.BIOMETRIC_ERROR_NO_HARDWARE:
                    out.put("available", false);
                    out.put("enrolled", false);
                    out.put("biometry_type", "none");
                    out.put("status_code", "no_hardware");
                    return out;
                case BiometricManager.BIOMETRIC_ERROR_HW_UNAVAILABLE:
                    out.put("available", false);
                    out.put("enrolled", false);
                    out.put("biometry_type", biometryType);
                    out.put("status_code", "hardware_unavailable");
                    return out;
                default:
                    out.put("available", false);
                    out.put("enrolled", false);
                    out.put("biometry_type", biometryType);
                    out.put("status_code", "hardware_unavailable");
                    return out;
            }
        }

        // API 28 (Android 9): BiometricPrompt exists, fall back to PackageManager feature detection.
        boolean hasHw = !biometryType.equals("none");
        out.put("available", hasHw);
        out.put("enrolled", hasHw);
        out.put("biometry_type", biometryType);
        out.put("status_code", hasHw ? "ready" : "no_hardware");
        return out;
    }

    private static JSONObject authenticate(
        Activity activity,
        String title,
        String subtitle,
        String cancelLabel
    ) throws Exception {
        JSONObject status = checkAvailability(activity);
        if (!status.optBoolean("available", false)) {
            String sc = status.optString("status_code", "no_hardware");
            if ("not_enrolled".equals(sc)) {
                throw new IllegalStateException("not_enrolled: No biometrics enrolled on this device");
            }
            throw new IllegalStateException("not_available: Biometric authentication is unavailable (" + sc + ")");
        }

        final String biometryType = status.optString("biometry_type", "biometric");
        final CountDownLatch latch = new CountDownLatch(1);
        final AtomicReference<JSONObject> successRef = new AtomicReference<>();
        final AtomicReference<Exception> errorRef = new AtomicReference<>();

        activity.runOnUiThread(() -> {
            try {
                BiometricPrompt.Builder builder = new BiometricPrompt.Builder(activity)
                    .setTitle(title.isEmpty() ? "Authenticate" : title)
                    .setNegativeButton(cancelLabel, activity.getMainExecutor(), (dialog, which) -> {
                        errorRef.compareAndSet(null, new IllegalStateException("user_cancelled: Authentication cancelled"));
                        latch.countDown();
                    });

                if (subtitle != null && !subtitle.trim().isEmpty()) {
                    builder.setSubtitle(subtitle);
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    builder.setAllowedAuthenticators(
                        BiometricManager.Authenticators.BIOMETRIC_STRONG
                            | BiometricManager.Authenticators.BIOMETRIC_WEAK
                    );
                }

                BiometricPrompt prompt = builder.build();
                CancellationSignal cancellationSignal = new CancellationSignal();
                prompt.authenticate(
                    cancellationSignal,
                    activity.getMainExecutor(),
                    new BiometricPrompt.AuthenticationCallback() {
                        @Override
                        public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult result) {
                            try {
                                JSONObject res = new JSONObject();
                                res.put("authenticated", true);
                                res.put("biometry_type", biometryType);
                                successRef.compareAndSet(null, res);
                            } catch (Exception e) {
                                errorRef.compareAndSet(null, new IllegalStateException("system_error: " + e.getMessage()));
                            } finally {
                                latch.countDown();
                            }
                        }

                        @Override
                        public void onAuthenticationError(int errorCode, CharSequence errString) {
                            String code = mapAndroidError(errorCode);
                            String msg = errString != null ? errString.toString() : code;
                            errorRef.compareAndSet(null, new IllegalStateException(code + ": " + msg));
                            latch.countDown();
                        }

                        @Override
                        public void onAuthenticationFailed() {
                            // Fired on an unrecognized biometric attempt while the system prompt stays open
                            // for retries; wait for final onAuthenticationSucceeded or onAuthenticationError.
                        }
                    }
                );
            } catch (Exception e) {
                errorRef.compareAndSet(null, new IllegalStateException("system_error: " + e.getMessage()));
                latch.countDown();
            }
        });

        try {
            latch.await();
        } catch (InterruptedException ie) {
            Thread.currentThread().interrupt();
            throw new IllegalStateException("user_cancelled: Biometric prompt interrupted");
        }

        if (errorRef.get() != null) {
            throw errorRef.get();
        }
        JSONObject result = successRef.get();
        if (result == null) {
            throw new IllegalStateException("auth_failed: Biometric authentication did not complete");
        }
        return result;
    }

    private static String mapAndroidError(int errorCode) {
        switch (errorCode) {
            case BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED:
            case BiometricPrompt.BIOMETRIC_ERROR_CANCELED:
            case BiometricPrompt.BIOMETRIC_ERROR_NEGATIVE_BUTTON:
                return "user_cancelled";
            case BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT:
            case BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT_PERMANENT:
                return "lockout";
            case BiometricPrompt.BIOMETRIC_ERROR_NO_BIOMETRICS:
                return "not_enrolled";
            case BiometricPrompt.BIOMETRIC_ERROR_HW_NOT_PRESENT:
            case BiometricPrompt.BIOMETRIC_ERROR_HW_UNAVAILABLE:
                return "not_available";
            default:
                return "system_error";
        }
    }

    private static String detectBiometryType(Context ctx) {
        PackageManager pm = ctx.getPackageManager();
        if (pm == null) {
            return "none";
        }
        boolean hasFace = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
            && pm.hasSystemFeature(PackageManager.FEATURE_FACE);
        boolean hasFingerprint = pm.hasSystemFeature(PackageManager.FEATURE_FINGERPRINT);
        boolean hasIris = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
            && pm.hasSystemFeature(PackageManager.FEATURE_IRIS);

        if (hasFace && hasFingerprint) {
            return "biometric";
        }
        if (hasFace) {
            return "face";
        }
        if (hasFingerprint) {
            return "fingerprint";
        }
        if (hasIris) {
            return "iris";
        }
        return "none";
    }
}
