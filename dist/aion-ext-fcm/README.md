# `aion-ext-fcm` (WebAssembly `#EXT` Plugin for AION)

Portable **Firebase Cloud Messaging (FCM) HTTP v1** plugin (`aion/fcm@1.0.0`) compiled to WebAssembly (`AION WASM Plugin ABI v1`).

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-fcm
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-fcm --global
```

## Functions (`aion/fcm@1.0.0`)
- `fcm.send_to_token(project_id, device_token, title, body, data?, access_token?) -> @FcmResult { message_id, ok }`
- `fcm.send_to_topic(project_id, topic, title, body, data?, access_token?) -> @FcmResult { message_id, ok }`
- `fcm.send_data(project_id, device_token, data, access_token?) -> @FcmResult { message_id, ok }`

## Usage in `.aion`

```aion
#CFG:ENV{FB_PROJ_ID, FCM_ACCESS_TOKEN}
#EXT:fcm = "aion/fcm@1.0"

#SRV0:HTTP[port:8080, proto:on]

#API_notify:#SRV0.POST["/v1/notify"] IN{token:str, title:str, body:str} OUT{message_id:str, ok:bool} {
  let res = fcm.send_to_token(CFG.FB_PROJ_ID, in.token, in.title, in.body, {screen: "orders"}, CFG.FCM_ACCESS_TOKEN) ? ERR(502, "fcm_error")
  {message_id: res.message_id, ok: res.ok} -> RET
}
```

## Optional Env Vars
- `FCM_ACCESS_TOKEN` (OAuth2 Bearer token fallback when `access_token` arg is omitted)
- `FCM_API_URL` (default `https://fcm.googleapis.com/v1`)
