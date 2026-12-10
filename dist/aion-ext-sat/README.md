# `aion-ext-sat` (WebAssembly `#EXT` Plugin for AION)

Portable SAT (México) Descarga Masiva de CFDIs plugin compiled to WebAssembly (`AION WASM Plugin ABI v1`) with PKCS#8 `.key`/`.cer` (CSD / e.firma) decryption, RSA-SHA1 XMLDSig signing, SOAP 1.1 client, ZIP package extraction, and CFDI 3.3/4.0 XML parsing.

## Install from GitHub (Go-style)

```bash
aion ext install github.com/GrupoEHO/aion-ext-sat
# Or globally:
aion ext install github.com/GrupoEHO/aion-ext-sat --global
```

## Functions
- `autenticar(cer_bytes: bytes, key_bytes: bytes, password: str, endpoint?: str) -> str`
- `solicitar_descarga(token: str, cer_bytes: bytes, key_bytes: bytes, password: str, rfc: str, fecha_inicio: str, fecha_fin: str, tipo_solicitud?: str, endpoint?: str) -> map<str,str>`
- `verificar_solicitud(token: str, cer_bytes: bytes, key_bytes: bytes, password: str, rfc: str, id_solicitud: str, endpoint?: str) -> map<str,any>`
- `descargar_paquete(token: str, cer_bytes: bytes, key_bytes: bytes, password: str, rfc: str, id_paquete: str, endpoint?: str) -> map<str,str>`
- `extraer_cfdis_zip(paquete_base64: str) -> list<map<str,str>>`
- `parse_cfdi_summary(xml: str) -> map<str,str>`
- `xml_get_tag(xml: str, tag: str) -> str`
- `xml_get_attr(xml: str, tag: str, attr: str) -> str`
- `validate_rfc(rfc: str) -> bool`

## Usage in `.aion`

```aion
#EXT:sat = "aion/sat@1.0"
#EXT:fs = "aion/fs@1.0"

#JOB_sat_egresos:CRON[schedule:"0 6 * * *"] {
  let cer = fs.read_bytes("certs/fiel.cer")
  let key = fs.read_bytes("certs/fiel.key")
  let token = sat.autenticar(cer, key, CFG.SAT_KEY_PASS)
  let sol = sat.solicitar_descarga(token, cer, key, CFG.SAT_KEY_PASS, CFG.SAT_RFC, "2026-12-01T00:00:00", "2026-12-09T23:59:59", "CFDI")
  LOG(sol.id_solicitud)
}
```
