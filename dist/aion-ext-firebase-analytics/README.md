# `aion-ext-firebase-analytics` (Hybrid Client `#EXT` Plugin for AION)

Plugin externo `#EXT` híbrido (`aion/firebase-analytics@1.0.0`, ABI v1) siguiendo las convenciones de [`github.com/GrupoEHO/aion-ext-firebase`](https://github.com/GrupoEHO/aion-ext-firebase).

## Instalación

```bash
aion ext install aion/firebase-analytics
# O directamente desde GitHub:
aion ext install github.com/GrupoEHO/aion-ext-firebase-analytics@v1.0.0
# O globalmente:
aion ext install github.com/GrupoEHO/aion-ext-firebase-analytics@v1.0.0 --global
```

## API (`scope: ["client"]`)
- `fa.init(config: map<str,any>) -> bool`
- `fa.log_event(name: str, params: map<str,any>) -> bool`
- `fa.log_screen_view(screen_name: str, screen_class: str) -> bool`
- `fa.set_user_id(uid: str) -> bool`
- `fa.set_user_property(name: str, value: str) -> bool`
- `fa.set_collection_enabled(enabled: bool) -> bool`

Todas las funciones son `async: true` y requieren `@err->...` en el nodo UI invocador (`E_MISSING_ERR_HANDLER`).

## Plataformas
- **Android:** Firebase Analytics SDK nativo (`com.google.firebase:firebase-analytics` vía BoM `33.7.0`), plugin `com.google.gms.google-services`, copia automática de `google-services.json` al módulo `:app` y permiso `com.google.android.gms.permission.AD_ID` (se puede remover en el manifest fusionado con `collect_ad_id = false` vía `tools:node="remove"`).
- **iOS:** `FirebaseAnalytics` + `FirebaseCore` vía SPM (`firebase-ios-sdk` `11.0.0`) + `GoogleService-Info.plist`.
- **Web / Desktop:** Firebase JS SDK (`firebase.analytics` / `window.__AION_FIREBASE_ANALYTICS__` / `gtag`), fallback a GA4 Measurement Protocol (`measurement_id` + `api_secret`), o no-op seguro cuando no hay configuración.
- **Simulador (`aion_sim`):** mock vía `ext_mocks` o no-op determinista devolviendo `true` (registrando cada llamada en `ext_calls`).

## Configuración en `aion.toml`

```toml
[ext.firebase_analytics]
google_services_json = "google-services.json"
google_service_info_plist = "GoogleService-Info.plist"
collect_ad_id = true
measurement_id = "G-XXXXXXXXXX"
api_secret = "YOUR_GA4_API_SECRET"
debug_mode = false
```

También puedes colocar `google-services.json` / `GoogleService-Info.plist` directamente en la raíz del proyecto AION o definir `FIREBASE_MEASUREMENT_ID` y `FIREBASE_API_SECRET` en `[client_env]`.

## Uso mínimo en AION

```aion
#EXT:fa = "aion/firebase-analytics@1.0"

#S_ready:bool = false
#S_last_event:str = "ninguno"

#ACT_bootstrap {
  #S_ready = fa.init({ "collection_enabled": true, "debug_mode": true });
  fa.log_screen_view("HomeScreen", "MainActivity");
  #S_last_event = "screen_view:HomeScreen"
}

#ACT_track_login {
  fa.set_user_id("usr_demo_001");
  fa.set_user_property("plan", "pro");
  fa.log_event("login", { "method": "email" });
  #S_last_event = "login"
}

#ACT_track_sale {
  fa.log_event("sale_completed", { "currency": "MXN", "value": 499.0, "items_count": 2 });
  #S_last_event = "sale_completed"
}

#N_root:ROOT[pad:16, w:100%, h:100%, bg:#F8FAFC]{#N_card}
  @init->RUN(#ACT_bootstrap)
  @err->TOAST("Error inicializando analítica")

#N_card:FLEX[dir:col, gap:12, pad:20, bg:#FFFFFF, r:16]{#N_btn_login, #N_btn_sale}
#N_btn_login:BTN[w:240, h:44, r:10, bg:#2563EB]{#N_lbl_login}
  @tap->RUN(#ACT_track_login)
  @err->TOAST("Error registrando login")
#N_lbl_login:TXT[size:14, weight:600, color:#FFFFFF]{"Login"}
#N_btn_sale:BTN[w:240, h:44, r:10, bg:#7C3AED]{#N_lbl_sale}
  @tap->RUN(#ACT_track_sale)
  @err->TOAST("Error registrando venta")
#N_lbl_sale:TXT[size:14, weight:600, color:#FFFFFF]{"Registrar venta"}
```
