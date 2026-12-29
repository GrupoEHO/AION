# `aion-ext-pdf` (WebAssembly + Client `#EXT` Plugin for AION)

Portable PDF generation, structured corporate layout rendering, inspection, and client download/print plugin (`AION WASM Plugin ABI v1`, `aion/pdf@1.1.0`).

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-pdf
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-pdf --global
```

## Functions (`aion/pdf@1.1.0`)
- `create_document(title: str, lines: list<str>, page_size?: str) -> bytes` (`LETTER`, `A4`, `LEGAL`) — backwards-compatible with `1.0.0`
- `create_table(title: str, headers: list<str>, rows: list<list<str>>, footer?: str) -> bytes` — backwards-compatible with `1.0.0`
- `render_document(spec: map<str, any>) -> bytes` — structured A4/Letter/Legal multi-page renderer with:
  - `theme`: hex colors (`primary`, `secondary`, `accent`, `accent_soft` — derived automatically as `12%` `accent` mixed over `#FFFFFF` if omitted, `text`, `muted`, `border`, `header_bg`, `header_text`, `row_alt_bg`, `card_bg`)
  - `header`: optional PNG (alpha via `/SMask` or flattened with `flatten: true` / `bg: "#FFFFFF"`) or JPEG `logo` (`bytes` or `data` as byte array / base64 / `data:image/...;base64,...`, or `url` fetched & converted by `aion_runtime.js`, plus `w`, `h`, `fit: contain`), two-column company (`left`) & metadata (`right`, where `lines` accepts plain strings or `{ text, badge?: bool, bg?: hex, color?: hex, radius?: number }` objects defaulting to `bg = theme.accent_soft`, `color = theme.accent`, `radius = 6`)
  - `blocks`: ordered list of `kv_grid`, `table` (percentage widths, `left`/`center`/`right` alignment, multiline wrap, repeated headers on page break), `totals` (accepts `bg` defaulting to `theme.accent_soft` and `radius`/`r` defaulting to `6`; renders all `items`, divider above `highlight`, and `highlight` text in `theme.accent` inside a rounded card), `text_block`, `spacer` — with optional `radius` / `r` (pt) on `kv_grid`, `table` (header & outer frame), and `totals` rendered via PDF Bézier curves (`c`)
  - `footer`: repeated per page with `{page}` / `{pages}` numbering
  - Full Spanish/Latin-1 UTF-8 support via PDF `WinAnsiEncoding` (`áéíóúÁÉÍÓÚñÑüÜ¿¡$€°–—•`)
- `save_or_download(data: bytes, filename: str) -> bool` (`async`, `scope: ["client"]`) — Web Blob download / Desktop native Save dialog
- `print_or_preview(data: bytes, filename: str) -> bool` (`async`, `scope: ["client"]`) — Web PDF viewer tab / Desktop native OS viewer
- `page_count(pdf: bytes) -> i32`
- `extract_text(pdf: bytes) -> str`

## Client Usage in `.aion`

```aion
#EXT:pdf = "aion/pdf@1.1"
#S_pdf:bytes = []
#S_ok:bool = false

#N_btn:BTN[w:180, h:44, r:8, bg:#0F3D73]{#N_lbl} @tap->{
  #S_pdf = pdf.render_document({
    page_size: "A4",
    header: {
      logo: { w: 110, h: 40, data: "data:image/png;base64,iVBORw0KGgo..." },
      left: { title: "PROMG" },
      right: {
        title: "COTIZACIÓN",
        lines: ["Vigencia: 15 días", { text: "Vendedor: Ana López", badge: true }]
      }
    },
    blocks: [
      { type: "kv_grid", radius: 8, title: "Cliente", items: [{ label: "Nombre", value: "ACME" }] },
      { type: "table", r: 6, columns: [{ label: "SKU" }, { label: "Importe", align: "right" }], rows: [["PLC-01", "$9,000.00"]] },
      { type: "totals", radius: 6, items: [{ label: "Subtotal", value: "$9,000.00" }, { label: "TOTAL", value: "$9,000.00", highlight: true }] }
    ]
  })
  #S_ok = pdf.save_or_download(#S_pdf, "cotizacion.pdf")
} @err->TOAST("Error generando PDF")
```

### `header.logo` options
- `bytes`: raw PNG or JPEG byte array (`list<i32>` / `Uint8Array`)
- `data`: base64 string (standard or URL-safe), `data:image/...;base64,...` URI, URL (resolved by `aion_runtime.js`), or byte array
- `url`: HTTP(S)/relative/`blob:` URL fetched & converted to PNG/JPEG bytes by `aion_runtime.js` before calling `plugin.wasm` (non-PNG/JPEG formats such as WebP/GIF/SVG are transcoded to PNG via `<canvas>`)
- `w`, `h`: bounding box size in pt (`fit: contain`)
- `flatten: true` or `bg: "#FFFFFF"`: composite PNG alpha onto a solid background color instead of emitting a PDF 1.4 `/SMask`
