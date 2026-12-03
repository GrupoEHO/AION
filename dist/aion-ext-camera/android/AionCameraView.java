package dev.aion.ext.camera;

import android.Manifest;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.camera.core.Camera;
import androidx.camera.core.CameraSelector;
import androidx.camera.core.ImageCapture;
import androidx.camera.core.ImageCaptureException;
import androidx.camera.core.Preview;
import androidx.camera.lifecycle.ProcessCameraProvider;
import androidx.camera.view.PreviewView;
import androidx.core.content.ContextCompat;
import androidx.lifecycle.Lifecycle;
import androidx.lifecycle.LifecycleOwner;
import androidx.lifecycle.LifecycleRegistry;

import com.google.common.util.concurrent.ListenableFuture;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

import dev.aion.ext.AionExtHost;

/**
 * Native Android CameraX widget for AION (`aion/camera@1.0.0`).
 * Works on both Android phones and tablets (automatic rear/front fallback).
 */
public class AionCameraView extends FrameLayout implements LifecycleOwner {
    private final AionExtHost host;
    private final LifecycleRegistry lifecycleRegistry;
    private final PreviewView previewView;
    private final TextView statusOverlay;
    private final ExecutorService cameraExecutor = Executors.newSingleThreadExecutor();

    private ProcessCameraProvider cameraProvider;
    private Camera camera;
    private ImageCapture imageCapture;

    private String currentFacing = "back";
    private boolean currentTorch = false;
    private boolean currentActive = true;
    private int lastCaptureSeq = 0;
    private boolean permissionGranted = false;

    public static View create(AionExtHost host) {
        return new AionCameraView(host);
    }

    public AionCameraView(AionExtHost host) {
        super(host.getActivity());
        this.host = host;
        this.lifecycleRegistry = new LifecycleRegistry(this);
        setBackgroundColor(Color.BLACK);

        previewView = new PreviewView(host.getActivity());
        previewView.setScaleType(PreviewView.ScaleType.FILL_CENTER);
        addView(previewView, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));

        statusOverlay = new TextView(host.getActivity());
        statusOverlay.setTextColor(Color.WHITE);
        statusOverlay.setGravity(Gravity.CENTER);
        statusOverlay.setText("Initializing camera...");
        addView(statusOverlay, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));

        this.currentFacing = resolveStringProp("facing", 2, "back");
        this.currentTorch = resolveBoolProp("torch", 3, false);
        this.lastCaptureSeq = resolveIntProp("capture", 4, 0);
        this.currentActive = resolveBoolProp("active", 5, true);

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
                bindCameraUseCases();
            }
        } else {
            unbindCamera();
        }
    }

    @Override
    protected void onDetachedFromWindow() {
        unbindCamera();
        lifecycleRegistry.setCurrentState(Lifecycle.State.DESTROYED);
        cameraExecutor.shutdown();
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
                    bindCameraUseCases();
                }
            } catch (Exception e) {
                statusOverlay.setVisibility(View.VISIBLE);
                statusOverlay.setText("Camera unavailable");
                emitError("E_CAMERA_UNAVAILABLE", e.getMessage() != null ? e.getMessage() : "Failed to obtain CameraProvider");
            }
        }, ContextCompat.getMainExecutor(host.getActivity()));
    }

    private void bindCameraUseCases() {
        if (cameraProvider == null || !permissionGranted || !currentActive) return;
        try {
            cameraProvider.unbindAll();

            CameraSelector selector = selectCameraSelector(cameraProvider, currentFacing);
            Preview preview = new Preview.Builder().build();
            preview.setSurfaceProvider(previewView.getSurfaceProvider());

            imageCapture = new ImageCapture.Builder()
                .setCaptureMode(ImageCapture.CAPTURE_MODE_MINIMIZE_LATENCY)
                .build();

            camera = cameraProvider.bindToLifecycle(this, selector, preview, imageCapture);
            boolean hasFlash = camera.getCameraInfo().hasFlashUnit();
            if (hasFlash) {
                camera.getCameraControl().enableTorch(currentTorch);
            }

            statusOverlay.setVisibility(View.GONE);
            JSONObject readyPayload = new JSONObject();
            readyPayload.put("facing", currentFacing);
            readyPayload.put("has_flash", hasFlash);
            readyPayload.put("ready", true);
            host.emitEvent("ready", readyPayload);
        } catch (Exception e) {
            statusOverlay.setVisibility(View.VISIBLE);
            statusOverlay.setText("Camera error");
            emitError("E_CAMERA_UNAVAILABLE", e.getMessage() != null ? e.getMessage() : "Failed to bind CameraX");
        }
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
        if (provider.hasCamera(preferred)) {
            return preferred;
        }
        if (provider.hasCamera(fallback)) {
            currentFacing = wantFront ? "back" : "front";
            return fallback;
        }
        throw new IllegalStateException("No camera hardware detected on this device");
    }

    private void syncFromSignals() {
        String nextFacing = resolveStringProp("facing", 2, "back");
        boolean nextTorch = resolveBoolProp("torch", 3, false);
        int nextCaptureSeq = resolveIntProp("capture", 4, lastCaptureSeq);
        boolean nextActive = resolveBoolProp("active", 5, true);

        boolean facingChanged = !nextFacing.equalsIgnoreCase(currentFacing);
        boolean activeChanged = nextActive != currentActive;
        boolean torchChanged = nextTorch != currentTorch;

        currentFacing = nextFacing;
        currentTorch = nextTorch;
        currentActive = nextActive;

        if (activeChanged) {
            if (currentActive) {
                bindCameraUseCases();
            } else {
                unbindCamera();
                statusOverlay.setVisibility(View.VISIBLE);
                statusOverlay.setText("Camera paused");
            }
        } else if (facingChanged && currentActive) {
            bindCameraUseCases();
        } else if (torchChanged && camera != null && camera.getCameraInfo().hasFlashUnit()) {
            camera.getCameraControl().enableTorch(currentTorch);
        }

        if (nextCaptureSeq != lastCaptureSeq) {
            lastCaptureSeq = nextCaptureSeq;
            capturePhoto();
        }
    }

    private void capturePhoto() {
        if (imageCapture == null || !currentActive) {
            emitError("E_CAPTURE_FAILED", "Camera is not active or ready for capture");
            return;
        }
        File outFile = new File(host.getActivity().getCacheDir(), "aion_photo_" + System.currentTimeMillis() + ".jpg");
        ImageCapture.OutputFileOptions opts = new ImageCapture.OutputFileOptions.Builder(outFile).build();
        imageCapture.takePicture(opts, cameraExecutor, new ImageCapture.OnImageSavedCallback() {
            @Override
            public void onImageSaved(@NonNull ImageCapture.OutputFileResults outputFileResults) {
                BitmapFactory.Options bounds = new BitmapFactory.Options();
                bounds.inJustDecodeBounds = true;
                BitmapFactory.decodeFile(outFile.getAbsolutePath(), bounds);
                try {
                    JSONObject payload = new JSONObject();
                    payload.put("path", outFile.getAbsolutePath());
                    payload.put("width", bounds.outWidth);
                    payload.put("height", bounds.outHeight);
                    payload.put("facing", currentFacing);
                    host.emitEvent("capture", payload);
                } catch (Exception ignored) {}
            }

            @Override
            public void onError(@NonNull ImageCaptureException exception) {
                emitError("E_CAPTURE_FAILED", exception.getMessage() != null ? exception.getMessage() : "Photo capture failed");
            }
        });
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
}
