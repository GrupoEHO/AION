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
  - `theme`: hex colors (`primary`, `secondary`, `accent`, `text`, `muted`, `border`, `header_bg`, `header_text`, `row_alt_bg`, `card_bg`)
  - `header`: optional JPEG `logo` (`bytes`, `w`, `h`, `fit: contain`), two-column company (`left`) & metadata (`right`)
  - `blocks`: ordered list of `kv_grid`, `table` (percentage widths, `left`/`center`/`right` alignment, multiline wrap, repeated headers on page break), `totals`, `text_block`, `spacer`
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
  #S_pdf = pdf.render_document({page_size: "A4", header: {left: {title: "PROMG"}, right: {title: "COTIZACIÓN"}}, blocks: []})
  #S_ok = pdf.save_or_download(#S_pdf, "cotizacion.pdf")
} @err->TOAST("Error generando PDF")
```
