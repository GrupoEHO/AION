# `aion-ext-biometrics` (Native Android & iOS `#EXT` Plugin for AION)

Plugin `#EXT` nativo de autenticación biométrica (`aion/biometrics@1.0.0`) para **Android** (`BiometricPrompt` / `BiometricManager`, API 28+, sin dependencias externas de Gradle) e **iOS** (`LocalAuthentication` / `LAContext`, Face ID, Touch ID y Optic ID).

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-biometrics
# O con versión fija:
aion ext install github.com/GrupoEHO/aion-ext-biometrics@v1.0.0
# O globalmente:
aion ext install github.com/GrupoEHO/aion-ext-biometrics --global
```

## Uso en `.aion`

```aion
#EXT:bio = "aion/biometrics@1.0"

#S_status:map<str, any> = {}
#S_auth:map<str, any> = {}
#S_unlocked:bool = false

#ACT_unlock {
  #S_status = bio.is_available();
  #S_auth = bio.authenticate("Desbloquear cuenta", "Confirma tu identidad", "Cancelar");
  #S_unlocked = #S_auth.authenticated
}
```

## API (`aion/biometrics@1.0.0`)

- `bio.is_available() -> @BiometricStatus`
  - `available: bool` — `true` si hay hardware biométrico disponible y configurado.
  - `enrolled: bool` — `true` si el usuario tiene biometría registrada.
  - `biometry_type: str` — `"face_id"`, `"touch_id"`, `"optic_id"`, `"fingerprint"`, `"face"`, `"iris"`, `"biometric"` o `"none"`.
  - `status_code: str` — `"ready"`, `"not_enrolled"`, `"no_hardware"`, `"hardware_unavailable"`, `"unsupported_os"` o `"lockout"`.
- `bio.authenticate(title: str, subtitle?: str, cancel_label?: str) -> @BiometricResult`
  - `authenticated: bool` — `true` cuando la autenticación fue exitosa.
  - `biometry_type: str` — tipo de biometría utilizada.
  - Errores (`@err`): `not_available`, `not_enrolled`, `user_cancelled`, `auth_failed`, `lockout`, `system_error`.

## Compilación

```bash
# Android
aion build android examples/biometrics_app.aion

# iOS
aion build ios examples/biometrics_app.aion
```
