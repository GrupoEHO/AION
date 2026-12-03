package dev.aion.ext.barcode;

import android.Manifest;
import android.annotation.SuppressLint;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.media.Image;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.camera.core.Camera;
import androidx.camera.core.CameraSelector;
import androidx.camera.core.ImageAnalysis;
import androidx.camera.core.ImageProxy;
import androidx.camera.core.Preview;
import androidx.camera.lifecycle.ProcessCameraProvider;
import androidx.camera.view.PreviewView;
import androidx.core.content.ContextCompat;
import androidx.lifecycle.Lifecycle;
import androidx.lifecycle.LifecycleOwner;
import androidx.lifecycle.LifecycleRegistry;

import com.google.common.util.concurrent.ListenableFuture;
import com.google.mlkit.vision.barcode.BarcodeScanner;
import com.google.mlkit.vision.barcode.BarcodeScannerOptions;
import com.google.mlkit.vision.barcode.BarcodeScanning;
import com.google.mlkit.vision.barcode.common.Barcode;
import com.google.mlkit.vision.common.InputImage;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import dev.aion.ext.AionExtHost;

/**
 * Native Android CameraX + Google ML Kit Barcode & QR Scanner widget for AION (`aion/barcode@1.0.0`).
 * Works offline on Android phones and tablets with automatic camera fallback and cooldown deduplication.
 */
public class AionBarcodeScannerView extends FrameLayout implements LifecycleOwner {
    private final AionExtHost host;
    private final LifecycleRegistry lifecycleRegistry;
    private final PreviewView previewView;
    private final TextView statusOverlay;
    private final ExecutorService analysisExecutor = Executors.newSingleThreadExecutor();
    private final BarcodeScanner scanner;

    private ProcessCameraProvider cameraProvider;
    private Camera camera;

    private String currentFacing = "back";
    private boolean currentTorch = false;
    private boolean currentActive = true;
    private int cooldownMs = 1200;
    private boolean permissionGranted = false;

    private String lastCode = "";
    private long lastEmitTimeMs = 0L;

    public static View create(AionExtHost host) {
        return new AionBarcodeScannerView(host);
    }

    public AionBarcodeScannerView(AionExtHost host) {
        super(host.getActivity());
        this.host = host;
        this.lifecycleRegistry = new LifecycleRegistry(this);
        setBackgroundColor(Color.BLACK);

        previewView = new PreviewView(host.getActivity());
        previewView.setScaleType(PreviewView.ScaleType.FILL_CENTER);
        addView(previewView, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));

        addView(new ReticleOverlay(host.getActivity()),
            new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));

        statusOverlay = new TextView(host.getActivity());
        statusOverlay.setTextColor(Color.WHITE);
        statusOverlay.setGravity(Gravity.CENTER);
        statusOverlay.setText("Initializing scanner...");
        addView(statusOverlay, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));

        String formatsRaw = resolveStringProp("formats", 2, "all");
        this.currentFacing = resolveStringProp("facing", 3, "back");
        this.currentTorch = resolveBoolProp("torch", 4, false);
        this.currentActive = resolveBoolProp("active", 5, true);
        this.cooldownMs = Math.max(0, resolveIntProp("cooldown_ms", 6, 1200));
        this.scanner = BarcodeScanning.getClient(buildScannerOptions(formatsRaw));

        host.addSignalListener(this::syncFromSignals);
        lifecycleRegistry.setCurrentState(Lifecycle.State.CREATED);
    }

    @NonNull
    @Override
    public Lifecycle getLifecycle() {
        return lifecycleRegistry;
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        lifecycleRegistry.setCurrentState(Lifecycle.State.RESUMED);
        requestCameraAndStart();
    }

    @Override
    protected void onVisibilityChanged(@NonNull View changedView, int visibility) {
        super.onVisibilityChanged(changedView, visibility);
        if (visibility == View.VISIBLE) {
            if (lifecycleRegistry.getCurrentState() != Lifecycle.State.RESUMED) {
                lifecycleRegistry.setCurrentState(Lifecycle.State.RESUMED);
            }
            if (permissionGranted && currentActive) {
                bindScannerUseCases();
            }
        } else {
            unbindCamera();
        }
    }

    @Override
    protected void onDetachedFromWindow() {
        unbindCamera();
        lifecycleRegistry.setCurrentState(Lifecycle.State.DESTROYED);
        scanner.close();
        analysisExecutor.shutdown();
        super.onDetachedFromWindow();
    }

    private void requestCameraAndStart() {
        host.requestPermission(
            Manifest.permission.CAMERA,
            () -> {
                permissionGranted = true;
                startCameraProvider();
            },
            () -> {
                permissionGranted = false;
                statusOverlay.setVisibility(View.VISIBLE);
                statusOverlay.setText("Camera permission denied");
                emitError("E_PERMISSION_DENIED", "Android CAMERA permission was denied by user");
            }
        );
    }

    private void startCameraProvider() {
        ListenableFuture<ProcessCameraProvider> future = ProcessCameraProvider.getInstance(host.getActivity());
        future.addListener(() -> {
            try {
                cameraProvider = future.get();
                if (currentActive) {
                    bindScannerUseCases();
                }
            } catch (Exception e) {
                statusOverlay.setVisibility(View.VISIBLE);
                statusOverlay.setText("Camera unavailable");
                emitError("E_CAMERA_UNAVAILABLE", e.getMessage() != null ? e.getMessage() : "Failed to obtain CameraProvider");
            }
        }, ContextCompat.getMainExecutor(host.getActivity()));
    }

    private void bindScannerUseCases() {
        if (cameraProvider == null || !permissionGranted || !currentActive) return;
        try {
            cameraProvider.unbindAll();

            CameraSelector selector = selectCameraSelector(cameraProvider, currentFacing);
            Preview preview = new Preview.Builder().build();
            preview.setSurfaceProvider(previewView.getSurfaceProvider());

            ImageAnalysis analysis = new ImageAnalysis.Builder()
                .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                .build();
            analysis.setAnalyzer(analysisExecutor, this::analyzeFrame);

            camera = cameraProvider.bindToLifecycle(this, selector, preview, analysis);
            if (camera.getCameraInfo().hasFlashUnit()) {
                camera.getCameraControl().enableTorch(currentTorch);
            }
            statusOverlay.setVisibility(View.GONE);
        } catch (Exception e) {
            statusOverlay.setVisibility(View.VISIBLE);
            statusOverlay.setText("Scanner error");
            emitError("E_CAMERA_UNAVAILABLE", e.getMessage() != null ? e.getMessage() : "Failed to bind BarcodeScanner");
        }
    }

    @SuppressLint("UnsafeOptInUsageError")
    private void analyzeFrame(@NonNull ImageProxy imageProxy) {
        if (!currentActive) {
            imageProxy.close();
            return;
        }
        Image mediaImage = imageProxy.getImage();
        if (mediaImage == null) {
            imageProxy.close();
            return;
        }
        InputImage inputImage = InputImage.fromMediaImage(mediaImage, imageProxy.getImageInfo().getRotationDegrees());
        scanner.process(inputImage)
            .addOnSuccessListener(barcodes -> {
                if (!currentActive || barcodes == null || barcodes.isEmpty()) return;
                for (Barcode barcode : barcodes) {
                    String raw = barcode.getRawValue();
                    if (raw == null || raw.isEmpty()) continue;
                    long now = System.currentTimeMillis();
                    if (raw.equals(lastCode) && (now - lastEmitTimeMs) < cooldownMs) {
                        continue;
                    }
                    lastCode = raw;
                    lastEmitTimeMs = now;
                    try {
                        JSONObject payload = new JSONObject();
                        payload.put("code", raw);
                        payload.put("format", formatName(barcode.getFormat()));
                        payload.put("raw_type", valueTypeName(barcode.getValueType()));
                        host.emitEvent("scan", payload);
                    } catch (Exception ignored) {}
                    break;
                }
            })
            .addOnFailureListener(e ->
                emitError("E_SCANNER_FAILED", e.getMessage() != null ? e.getMessage() : "ML Kit barcode analysis error")
            )
            .addOnCompleteListener(task -> imageProxy.close());
    }

    private void unbindCamera() {
        if (cameraProvider != null) {
            try {
                cameraProvider.unbindAll();
            } catch (Exception ignored) {}
        }
        camera = null;
    }

    private CameraSelector selectCameraSelector(ProcessCameraProvider provider, String facing) throws Exception {
        boolean wantFront = "front".equalsIgnoreCase(facing);
        CameraSelector preferred = wantFront ? CameraSelector.DEFAULT_FRONT_CAMERA : CameraSelector.DEFAULT_BACK_CAMERA;
        CameraSelector fallback = wantFront ? CameraSelector.DEFAULT_BACK_CAMERA : CameraSelector.DEFAULT_FRONT_CAMERA;
        if (provider.hasCamera(preferred)) return preferred;
        if (provider.hasCamera(fallback)) {
            currentFacing = wantFront ? "back" : "front";
            return fallback;
        }
        throw new IllegalStateException("No camera hardware detected on this device");
    }

    private void syncFromSignals() {
        String nextFacing = resolveStringProp("facing", 3, "back");
        boolean nextTorch = resolveBoolProp("torch", 4, false);
        boolean nextActive = resolveBoolProp("active", 5, true);

        boolean facingChanged = !nextFacing.equalsIgnoreCase(currentFacing);
        boolean activeChanged = nextActive != currentActive;
        boolean torchChanged = nextTorch != currentTorch;

        currentFacing = nextFacing;
        currentTorch = nextTorch;
        currentActive = nextActive;

        if (activeChanged) {
            if (currentActive) {
                bindScannerUseCases();
            } else {
                unbindCamera();
                statusOverlay.setVisibility(View.VISIBLE);
                statusOverlay.setText("Scanner paused");
            }
        } else if (facingChanged && currentActive) {
            bindScannerUseCases();
        } else if (torchChanged && camera != null && camera.getCameraInfo().hasFlashUnit()) {
            camera.getCameraControl().enableTorch(currentTorch);
        }
    }

    private BarcodeScannerOptions buildScannerOptions(String formatsRaw) {
        if (formatsRaw == null || formatsRaw.trim().isEmpty() || "all".equalsIgnoreCase(formatsRaw.trim())) {
            return new BarcodeScannerOptions.Builder()
                .setBarcodeFormats(Barcode.FORMAT_ALL_FORMATS)
                .build();
        }
        List<Integer> list = new ArrayList<>();
        for (String token : formatsRaw.split(",")) {
            String t = token.trim().toUpperCase(Locale.US).replace("-", "").replace("_", "");
            switch (t) {
                case "QR":
                case "QRCODE": list.add(Barcode.FORMAT_QR_CODE); break;
                case "EAN13": list.add(Barcode.FORMAT_EAN_13); break;
                case "EAN8": list.add(Barcode.FORMAT_EAN_8); break;
                case "UPCA": list.add(Barcode.FORMAT_UPC_A); break;
                case "UPCE": list.add(Barcode.FORMAT_UPC_E); break;
                case "CODE128": list.add(Barcode.FORMAT_CODE_128); break;
                case "CODE39": list.add(Barcode.FORMAT_CODE_39); break;
                case "CODE93": list.add(Barcode.FORMAT_CODE_93); break;
                case "CODABAR": list.add(Barcode.FORMAT_CODABAR); break;
                case "ITF": list.add(Barcode.FORMAT_ITF); break;
                case "DATAMATRIX": list.add(Barcode.FORMAT_DATA_MATRIX); break;
                case "PDF417": list.add(Barcode.FORMAT_PDF417); break;
                case "AZTEC": list.add(Barcode.FORMAT_AZTEC); break;
                default: break;
            }
        }
        if (list.isEmpty()) {
            return new BarcodeScannerOptions.Builder()
                .setBarcodeFormats(Barcode.FORMAT_ALL_FORMATS)
                .build();
        }
        int first = list.get(0);
        int[] rest = new int[list.size() - 1];
        for (int i = 1; i < list.size(); i++) rest[i - 1] = list.get(i);
        return new BarcodeScannerOptions.Builder()
            .setBarcodeFormats(first, rest)
            .build();
    }

    private static String formatName(int format) {
        switch (format) {
            case Barcode.FORMAT_QR_CODE: return "QR_CODE";
            case Barcode.FORMAT_EAN_13: return "EAN_13";
            case Barcode.FORMAT_EAN_8: return "EAN_8";
            case Barcode.FORMAT_UPC_A: return "UPC_A";
            case Barcode.FORMAT_UPC_E: return "UPC_E";
            case Barcode.FORMAT_CODE_128: return "CODE_128";
            case Barcode.FORMAT_CODE_39: return "CODE_39";
            case Barcode.FORMAT_CODE_93: return "CODE_93";
            case Barcode.FORMAT_CODABAR: return "CODABAR";
            case Barcode.FORMAT_ITF: return "ITF";
            case Barcode.FORMAT_DATA_MATRIX: return "DATA_MATRIX";
            case Barcode.FORMAT_PDF417: return "PDF417";
            case Barcode.FORMAT_AZTEC: return "AZTEC";
            default: return "UNKNOWN";
        }
    }

    private static String valueTypeName(int vt) {
        switch (vt) {
            case Barcode.TYPE_URL: return "URL";
            case Barcode.TYPE_PRODUCT: return "PRODUCT";
            case Barcode.TYPE_ISBN: return "ISBN";
            case Barcode.TYPE_WIFI: return "WIFI";
            case Barcode.TYPE_EMAIL: return "EMAIL";
            case Barcode.TYPE_PHONE: return "PHONE";
            case Barcode.TYPE_SMS: return "SMS";
            case Barcode.TYPE_CONTACT_INFO: return "CONTACT";
            case Barcode.TYPE_GEO: return "GEO";
            default: return "TEXT";
        }
    }

    private void emitError(String code, String message) {
        try {
            JSONObject payload = new JSONObject();
            payload.put("code", code);
            payload.put("message", message);
            host.emitEvent("error", payload);
        } catch (Exception ignored) {}
    }

    private Object resolveArgRaw(String key, int posIdx) {
        JSONArray args = host.getArgs();
        if (args == null) return null;
        for (int i = 0; i < args.length(); i++) {
            JSONObject a = args.optJSONObject(i);
            if (a != null && "named".equals(a.optString("arg_kind"))) {
                JSONObject nv = a.optJSONObject("value");
                if (nv != null && key.equals(nv.optString("key"))) {
                    return unwrapArgValue(nv.optJSONObject("value"));
                }
            }
        }
        if (posIdx < args.length()) {
            JSONObject a = args.optJSONObject(posIdx);
            if (a != null && !"named".equals(a.optString("arg_kind"))) {
                return unwrapArgValue(a);
            }
        }
        return null;
    }

    private Object unwrapArgValue(JSONObject a) {
        if (a == null) return null;
        String kind = a.optString("arg_kind");
        if ("node_ref".equals(kind)) {
            return host.getSignal(a.optString("value"));
        }
        return a.opt("value");
    }

    private String resolveStringProp(String key, int posIdx, String defVal) {
        Object v = resolveArgRaw(key, posIdx);
        return v == null ? defVal : String.valueOf(v);
    }

    private boolean resolveBoolProp(String key, int posIdx, boolean defVal) {
        Object v = resolveArgRaw(key, posIdx);
        if (v == null) return defVal;
        if (v instanceof Boolean) return (Boolean) v;
        if (v instanceof Number) return ((Number) v).doubleValue() != 0.0;
        return "true".equalsIgnoreCase(String.valueOf(v)) || "1".equals(String.valueOf(v));
    }

    private int resolveIntProp(String key, int posIdx, int defVal) {
        Object v = resolveArgRaw(key, posIdx);
        if (v instanceof Number) return ((Number) v).intValue();
        try { return v != null ? Integer.parseInt(String.valueOf(v)) : defVal; } catch (Exception e) { return defVal; }
    }

    /** Clean corner reticle viewfinder overlay. */
    private static class ReticleOverlay extends View {
        private final Paint cornerPaint = new Paint(Paint.ANTI_ALIAS_FLAG);

        ReticleOverlay(android.content.Context ctx) {
            super(ctx);
            cornerPaint.setColor(Color.parseColor("#38BDF8"));
            cornerPaint.setStyle(Paint.Style.STROKE);
            cornerPaint.setStrokeWidth(6f);
            cornerPaint.setStrokeCap(Paint.Cap.ROUND);
        }

        @Override
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            float w = getWidth();
            float h = getHeight();
            float boxW = w * 0.72f;
            float boxH = Math.min(h * 0.55f, boxW * 0.75f);
            float left = (w - boxW) / 2f;
            float top = (h - boxH) / 2f;
            float right = left + boxW;
            float bottom = top + boxH;
            float len = Math.min(boxW, boxH) * 0.16f;

            // Top-left
            canvas.drawLine(left, top + len, left, top, cornerPaint);
            canvas.drawLine(left, top, left + len, top, cornerPaint);
            // Top-right
            canvas.drawLine(right - len, top, right, top, cornerPaint);
            canvas.drawLine(right, top, right, top + len, cornerPaint);
            // Bottom-left
            canvas.drawLine(left, bottom - len, left, bottom, cornerPaint);
            canvas.drawLine(left, bottom, left + len, bottom, cornerPaint);
            // Bottom-right
            canvas.drawLine(right - len, bottom, right, bottom, cornerPaint);
            canvas.drawLine(right, bottom, right, bottom - len, cornerPaint);
        }
    }
}
