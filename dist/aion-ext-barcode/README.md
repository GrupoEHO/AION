# `aion-ext-barcode` (Native Android `#EXT` Plugin for AION)

External **Android CameraX + Google ML Kit Barcode & QR Scanner** library (`aion/barcode@1.0.0`) for Android phones and tablets (100% on-device offline decoding, comparable to Flutter's `mobile_scanner`).

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-barcode
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-barcode --global
```

## Supported Formats (`formats` prop)
- `"all"` (default — scans all 1D & 2D formats)
- Or comma-separated list: `"QR,EAN13,EAN8,UPCA,UPCE,CODE128,CODE39,CODE93,CODABAR,ITF,DATAMATRIX,PDF417,AZTEC"`

## Features
- Native **CameraX** + **Google ML Kit** (`com.google.mlkit:barcode-scanning:17.3.0`) offline on-device scanner.
- Works on **Android phones and tablets** (automatic rear/front camera fallback, rotation-aware, viewfinder reticle overlay).
- Built-in cooldown deduplication (`cooldown_ms`, default `1200` ms) to avoid duplicate triggers.
- Automatic runtime `android.permission.CAMERA` request.
- Reactive AION signal bindings: `facing`, `torch`, `active`.

## Typed Events (`aion/barcode@1.0.0`)
- `@scan` -> `@BarcodeResult { code: str, format: str, raw_type: str }`
- `@error` -> `@BarcodeError { code: str, message: str }`

## Usage in `.aion`

```aion
#EXT:bc = "aion/barcode@1.0"

#S_code:str = "Apunta a un codigo..."
#S_format:str = "-"
#S_torch:bool = false
#S_active:bool = true

#N_root:ROOT[pad_x:16, pad_y:16, w:100%, h:100%, bg:#0F172A]{#N_col}
#N_col:FLEX[dir:v, justify:s, align:c, gap:12]{#N_scanner, #N_row, #N_res}

#N_scanner:bc.BarcodeScanner[w:350, h:360, formats:"QR,EAN13,CODE128", torch:#S_torch, active:#S_active]{}
  @scan->{ #S_code = item.code; #S_format = item.format; BEEP() }
  @error->TOAST(item.message)

#N_row:FLEX[dir:h, justify:c, align:c, gap:10]{#N_btn_torch, #N_btn_pause}
#N_btn_torch:BTN[w:130, h:44, r:8, bg:#2563EB]{#N_t_torch} @tap->#S_torch = !#S_torch
#N_t_torch:TXT[size:14, weight:600, color:#FFFFFF]{"Linterna"}

#N_btn_pause:BTN[w:130, h:44, r:8, bg:#334155]{#N_t_pause} @tap->#S_active = !#S_active
#N_t_pause:TXT[size:14, weight:600, color:#FFFFFF]{"Pausar / Seguir"}

#N_res:TXT[size:16, weight:700, color:#38BDF8]{"[{#S_format}] {#S_code}"}
```
