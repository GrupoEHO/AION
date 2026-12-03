# `aion-ext-camera` (Native Android `#EXT` Plugin for AION)

External **Android CameraX** library (`aion/camera@1.0.0`) for Android phones and tablets.

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-camera
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-camera --global
```

## Features
- Native **CameraX** live preview (`PreviewView`) and photo capture (`ImageCapture`).
- Works on **Android phones and tablets** (automatic rear/front camera fallback, orientation-aware, `android.hardware.camera.any` with `required="false"`).
- Automatic runtime `android.permission.CAMERA` request.
- Reactive AION signal bindings:
  - `facing`: `"back"` or `"front"` (or `#S_facing:str`)
  - `torch`: `true` / `false` (or `#S_torch:bool`)
  - `capture`: `#S_capture_seq:i32` (incrementing triggers JPEG photo capture)
  - `active`: `true` / `false` (or `#S_active:bool` to pause/resume preview)

## Typed Events (`aion/camera@1.0.0`)
- `@capture` -> `@PhotoResult { path: str, width: i32, height: i32, facing: str }`
- `@ready` -> `@CameraState { facing: str, has_flash: bool, ready: bool }`
- `@error` -> `@CameraError { code: str, message: str }`

## Usage in `.aion`

```aion
#EXT:cam = "aion/camera@1.0"

#S_facing:str = "back"
#S_torch:bool = false
#S_capture_seq:i32 = 0
#S_last_photo:str = "Sin foto"

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:c, gap:12]{#N_cam, #N_row, #N_info}

#N_cam:cam.CameraView[w:350, h:420, facing:#S_facing, torch:#S_torch, capture:#S_capture_seq]{}
  @capture->#S_last_photo = item.path
  @error->TOAST(item.message)

#N_row:FLEX[dir:h, justify:c, align:c, gap:10]{#N_btn_shot, #N_btn_torch, #N_btn_flip}
#N_btn_shot:BTN[w:110, h:44, r:8, bg:#2563EB]{#N_t_shot} @tap->#S_capture_seq = #S_capture_seq + 1
#N_t_shot:TXT[size:14, weight:600, color:#FFFFFF]{"Foto"}

#N_btn_torch:BTN[w:100, h:44, r:8, bg:#334155]{#N_t_torch} @tap->#S_torch = !#S_torch
#N_t_torch:TXT[size:14, weight:600, color:#FFFFFF]{"Flash"}

#N_btn_flip:BTN[w:110, h:44, r:8, bg:#334155]{#N_t_flip}
  @tap if #S_facing == "back" -> #S_facing = "front"
  @tap if #S_facing == "front" -> #S_facing = "back"
#N_t_flip:TXT[size:14, weight:600, color:#FFFFFF]{"Voltear"}

#N_info:TXT[size:13, weight:500, color:#E2E8F0]{"{#S_last_photo}"}
```
