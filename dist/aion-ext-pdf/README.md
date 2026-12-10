# `aion-ext-pdf` (WebAssembly `#EXT` Plugin for AION)

Portable PDF generation and inspection plugin compiled to WebAssembly (`AION WASM Plugin ABI v1`).

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-pdf
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-pdf --global
```

## Functions
- `create_document(title: str, lines: list<str>, page_size?: str) -> bytes` (`LETTER`, `A4`, `LEGAL`)
- `create_table(title: str, headers: list<str>, rows: list<list<str>>, footer?: str) -> bytes`
- `page_count(pdf: bytes) -> i32`
- `extract_text(pdf: bytes) -> str`

## Usage in `.aion`

```aion
#EXT:pdf = "aion/pdf@1.0"

#API_quote:#SRV0.POST["/v1/quote-pdf"] IN{title:str, lines:list<str>} OUT{size:i32, pages:i32} {
  let doc = pdf.create_document(in.title, in.lines, "LETTER")
  let pages = pdf.page_count(doc)
  {size: LEN(doc), pages: pages} -> RET
}
```
