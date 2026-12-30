use std::slice;

use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
use qrcodegen::{QrCode, QrCodeEcc};
use serde_json::{json, Value};

/// AION WASM Plugin ABI v1 allocator export.
#[no_mangle]
pub extern "C" fn aion_alloc(len: i32) -> i32 {
    if len <= 0 {
        return 0;
    }
    let mut buf = Vec::<u8>::with_capacity(len as usize);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr as i32
}

/// AION WASM Plugin ABI v1 invocation export.
#[no_mangle]
pub extern "C" fn aion_invoke(req_ptr: i32, req_len: i32) -> i64 {
    let req_bytes = unsafe { slice::from_raw_parts(req_ptr as *const u8, req_len as usize) };
    let response_json = match handle_request(req_bytes) {
        Ok(ok_val) => json!({ "ok": ok_val }),
        Err(err_msg) => json!({ "err": err_msg }),
    };

    let out_bytes = serde_json::to_vec(&response_json)
        .unwrap_or_else(|_| b"{\"err\":\"serialize_error\"}".to_vec());
    let out_len = out_bytes.len() as i32;
    let out_ptr = out_bytes.as_ptr() as i32;
    std::mem::forget(out_bytes);
    pack_ptr_len(out_ptr, out_len)
}

fn pack_ptr_len(ptr: i32, len: i32) -> i64 {
    (((ptr as u32) as u64) << 32 | ((len as u32) as u64)) as i64
}

fn bytes_to_json(bytes: Vec<u8>) -> Value {
    Value::Array(bytes.into_iter().map(Value::from).collect())
}

fn arg_str(args: &[Value], idx: usize) -> Result<String, String> {
    args.get(idx)
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .ok_or_else(|| format!("bad_request: missing string arg {idx}"))
}

fn opt_arg_str(args: &[Value], idx: usize) -> Option<String> {
    args.get(idx).and_then(Value::as_str).map(|s| s.to_string())
}

fn arg_str_list(args: &[Value], idx: usize) -> Result<Vec<String>, String> {
    let arr = args
        .get(idx)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("bad_request: missing list<str> arg {idx}"))?;
    Ok(arr
        .iter()
        .map(|v| v.as_str().unwrap_or_default().to_string())
        .collect())
}

fn arg_bytes(args: &[Value], idx: usize) -> Result<Vec<u8>, String> {
    let arr = args
        .get(idx)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("bad_request: missing bytes arg {idx}"))?;
    value_to_bytes(arr)
}

fn value_to_bytes(arr: &[Value]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        let n = v
            .as_u64()
            .and_then(|u| u8::try_from(u).ok())
            .or_else(|| {
                v.as_f64().and_then(|f| {
                    if f.is_finite() && f >= 0.0 && f <= 255.0 && f.fract() == 0.0 {
                        Some(f as u8)
                    } else {
                        None
                    }
                })
            })
            .ok_or_else(|| "invalid_pdf: non-byte element".to_string())?;
        out.push(n);
    }
    Ok(out)
}

fn handle_request(req_bytes: &[u8]) -> Result<Value, String> {
    let req: Value =
        serde_json::from_slice(req_bytes).map_err(|e| format!("bad_request: {e}"))?;
    let fn_name = req
        .get("fn")
        .and_then(Value::as_str)
        .ok_or_else(|| "bad_request: missing `fn`".to_string())?;
    let args = req
        .get("args")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    match fn_name {
        "create_document" => {
            let title = arg_str(&args, 0)?;
            let lines = arg_str_list(&args, 1)?;
            let page_size = opt_arg_str(&args, 2).unwrap_or_else(|| "LETTER".to_string());
            let (pw, ph) = page_dimensions(&page_size);
            let pdf = build_text_pdf(&title, &lines, pw, ph);
            Ok(bytes_to_json(pdf))
        }
        "create_table" => {
            let title = arg_str(&args, 0)?;
            let headers = arg_str_list(&args, 1)?;
            let rows_val = args
                .get(2)
                .and_then(Value::as_array)
                .ok_or_else(|| "bad_request: missing rows".to_string())?;
            let mut rows = Vec::with_capacity(rows_val.len());
            for r in rows_val {
                let cols = r
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|c| c.as_str().unwrap_or_default().to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                rows.push(cols);
            }
            let footer = opt_arg_str(&args, 3);
            let pdf = build_table_pdf(&title, &headers, &rows, footer.as_deref());
            Ok(bytes_to_json(pdf))
        }
        "render_document" => {
            let spec = args
                .first()
                .and_then(Value::as_object)
                .ok_or_else(|| "bad_request: render_document expects a spec object".to_string())?;
            let pdf = render_structured_document(spec)?;
            Ok(bytes_to_json(pdf))
        }
        "save_or_download" => Err(
            "bad_request: save_or_download is a client runtime action (Web/Desktop/Android/iOS)"
                .to_string(),
        ),
        "print_or_preview" => Err(
            "bad_request: print_or_preview is a client runtime action (Web/Desktop/Android/iOS)"
                .to_string(),
        ),
        "page_count" => {
            let pdf = arg_bytes(&args, 0)?;
            if !pdf.starts_with(b"%PDF-") {
                return Err("invalid_pdf: missing %PDF- header".to_string());
            }
            Ok(Value::from(count_pdf_pages(&pdf)))
        }
        "extract_text" => {
            let pdf = arg_bytes(&args, 0)?;
            if !pdf.starts_with(b"%PDF-") {
                return Err("invalid_pdf: missing %PDF- header".to_string());
            }
            Ok(Value::String(extract_pdf_text(&pdf)))
        }
        other => Err(format!("bad_request: unknown fn `{other}`")),
    }
}

fn page_dimensions(size: &str) -> (f64, f64) {
    match size.trim().to_ascii_uppercase().as_str() {
        "A4" => (595.0, 842.0),
        "LEGAL" => (612.0, 1008.0),
        _ => (612.0, 792.0), // LETTER
    }
}

/// Convert UTF-8 character to Windows-1252 (WinAnsiEncoding) byte when representable.
fn char_to_winansi(ch: char) -> u8 {
    let cp = ch as u32;
    if (0x20..=0x7E).contains(&cp) {
        return cp as u8;
    }
    if (0xA0..=0xFF).contains(&cp) {
        return cp as u8;
    }
    match ch {
        '€' => 0x80,
        '‚' => 0x82,
        '„' => 0x84,
        '…' => 0x85,
        '†' => 0x86,
        '‡' => 0x87,
        '‰' => 0x89,
        '‘' => 0x91,
        '’' => 0x92,
        '“' => 0x93,
        '”' => 0x94,
        '•' => 0x95,
        '–' => 0x96,
        '—' => 0x97,
        '™' => 0x99,
        'š' => 0x9A,
        '›' => 0x9B,
        'œ' => 0x9C,
        'ž' => 0x9E,
        'Ÿ' => 0x9F,
        _ => b' ',
    }
}

/// Encode string as a PDF literal string using WinAnsiEncoding (Latin-1 / Spanish accents, ñ, $, €).
fn pdf_escape_winansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let b = char_to_winansi(ch);
        match b {
            b'\\' => out.push_str("\\\\"),
            b'(' => out.push_str("\\("),
            b')' => out.push_str("\\)"),
            0x20..=0x7E => out.push(b as char),
            other => out.push_str(&format!("\\{other:03o}")),
        }
    }
    out
}

/// Approximate character width in PDF em-units (1/1000) for Helvetica / Helvetica-Bold.
fn approx_char_width_em(ch: char, bold: bool) -> f64 {
    let base = match ch {
        ' ' => 278.0,
        'i' | 'l' | 'I' | '|' | '!' | '.' | ',' | ':' | ';' | '\'' => 278.0,
        'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '{' | '}' => 333.0,
        'm' | 'w' | 'M' | 'W' => 833.0,
        '@' | '%' | '—' => 900.0,
        '0'..='9' | '$' | '€' | '-' | '–' => 556.0,
        'A'..='Z' | 'Á' | 'É' | 'Í' | 'Ó' | 'Ú' | 'Ñ' | 'Ü' => 667.0,
        'a'..='z' | 'á' | 'é' | 'í' | 'ó' | 'ú' | 'ñ' | 'ü' => 520.0,
        _ => 500.0,
    };
    if bold {
        base * 1.07
    } else {
        base
    }
}

fn measure_text(s: &str, font_size: f64, bold: bool) -> f64 {
    let total_em: f64 = s.chars().map(|c| approx_char_width_em(c, bold)).sum();
    (total_em / 1000.0) * font_size
}

fn measure_text_font(s: &str, font_size: f64, bold: bool, mono: bool) -> f64 {
    if mono {
        return (s.chars().count() as f64) * 0.6 * font_size;
    }
    measure_text(s, font_size, bold)
}

fn wrap_text(text: &str, max_width: f64, font_size: f64, bold: bool) -> Vec<String> {
    wrap_text_font(text, max_width, font_size, bold, false)
}

fn wrap_text_font(
    text: &str,
    max_width: f64,
    font_size: f64,
    bold: bool,
    mono: bool,
) -> Vec<String> {
    if max_width <= 8.0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        if raw_line.trim().is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in raw_line.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if measure_text_font(&candidate, font_size, bold, mono) <= max_width {
                current = candidate;
            } else {
                if !current.is_empty() {
                    lines.push(current);
                }
                if measure_text_font(word, font_size, bold, mono) <= max_width {
                    current = word.to_string();
                } else {
                    // Hard-break very long token (e.g. SAT seals / Cadena Original without spaces)
                    let mut chunk = String::new();
                    for ch in word.chars() {
                        let next = format!("{chunk}{ch}");
                        if !chunk.is_empty()
                            && measure_text_font(&next, font_size, bold, mono) > max_width
                        {
                            lines.push(chunk);
                            chunk = ch.to_string();
                        } else {
                            chunk = next;
                        }
                    }
                    current = chunk;
                }
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[derive(Clone, Copy, Debug)]
struct Rgb {
    r: f64,
    g: f64,
    b: f64,
}

impl Rgb {
    fn from_hex(raw: &str, fallback: Rgb) -> Rgb {
        let h = raw.trim().trim_start_matches('#');
        if h.len() == 6 {
            let r = u8::from_str_radix(&h[0..2], 16).ok();
            let g = u8::from_str_radix(&h[2..4], 16).ok();
            let b = u8::from_str_radix(&h[4..6], 16).ok();
            if let (Some(r), Some(g), Some(b)) = (r, g, b) {
                return Rgb {
                    r: (r as f64) / 255.0,
                    g: (g as f64) / 255.0,
                    b: (b as f64) / 255.0,
                };
            }
        } else if h.len() == 3 {
            let chars: Vec<char> = h.chars().collect();
            let parse_d = |c: char| u8::from_str_radix(&format!("{c}{c}"), 16).ok();
            if let (Some(r), Some(g), Some(b)) = (parse_d(chars[0]), parse_d(chars[1]), parse_d(chars[2])) {
                return Rgb {
                    r: (r as f64) / 255.0,
                    g: (g as f64) / 255.0,
                    b: (b as f64) / 255.0,
                };
            }
        }
        fallback
    }

    fn fill_cmd(&self) -> String {
        format!("{:.3} {:.3} {:.3} rg", self.r, self.g, self.b)
    }

    fn stroke_cmd(&self) -> String {
        format!("{:.3} {:.3} {:.3} RG", self.r, self.g, self.b)
    }

    fn mix_with_white(self, ratio: f64) -> Rgb {
        let t = ratio.clamp(0.0, 1.0);
        Rgb {
            r: self.r * t + (1.0 - t),
            g: self.g * t + (1.0 - t),
            b: self.b * t + (1.0 - t),
        }
    }
}

#[derive(Clone, Debug)]
struct PdfTheme {
    primary: Rgb,
    secondary: Rgb,
    accent: Rgb,
    accent_soft: Rgb,
    text: Rgb,
    muted: Rgb,
    border: Rgb,
    header_bg: Rgb,
    header_text: Rgb,
    row_alt_bg: Rgb,
    card_bg: Rgb,
}

impl PdfTheme {
    fn from_value(v: Option<&Value>) -> Self {
        let m = v.and_then(Value::as_object);
        let get = |k: &str, fb: Rgb| -> Rgb {
            m.and_then(|o| o.get(k))
                .and_then(Value::as_str)
                .map(|s| Rgb::from_hex(s, fb))
                .unwrap_or(fb)
        };
        let primary = get(
            "primary",
            Rgb {
                r: 0.059,
                g: 0.239,
                b: 0.451,
            },
        );
        let secondary = get(
            "secondary",
            Rgb {
                r: 0.200,
                g: 0.255,
                b: 0.333,
            },
        );
        let accent = get(
            "accent",
            Rgb {
                r: 0.145,
                g: 0.388,
                b: 0.922,
            },
        );
        let accent_soft = get("accent_soft", accent.mix_with_white(0.12));
        let text = get(
            "text",
            Rgb {
                r: 0.059,
                g: 0.090,
                b: 0.165,
            },
        );
        let muted = get(
            "muted",
            Rgb {
                r: 0.392,
                g: 0.455,
                b: 0.545,
            },
        );
        let border = get(
            "border",
            Rgb {
                r: 0.886,
                g: 0.910,
                b: 0.941,
            },
        );
        let header_bg = get("header_bg", primary);
        let header_text = get(
            "header_text",
            Rgb {
                r: 1.0,
                g: 1.0,
                b: 1.0,
            },
        );
        let row_alt_bg = get(
            "row_alt_bg",
            Rgb {
                r: 0.973,
                g: 0.980,
                b: 0.988,
            },
        );
        let card_bg = get(
            "card_bg",
            Rgb {
                r: 0.973,
                g: 0.980,
                b: 0.988,
            },
        );
        Self {
            primary,
            secondary,
            accent,
            accent_soft,
            text,
            muted,
            border,
            header_bg,
            header_text,
            row_alt_bg,
            card_bg,
        }
    }
}

#[derive(Clone, Debug)]
struct EmbeddedImage {
    width: u32,
    height: u32,
    color_space: &'static str,
    filter: &'static str,
    bytes: Vec<u8>,
    smask_zlib: Option<Vec<u8>>,
}

const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const MAX_LOGO_DIM: u32 = 8192;
const MAX_PNG_INFLATE_BYTES: usize = 64 * 1024 * 1024;

/// Decode standard or URL-safe base64 (ignoring ASCII whitespace, optional padding).
fn decode_base64_str(input: &str) -> Result<Vec<u8>, String> {
    let mut vals = Vec::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            break;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err("bad_request: invalid base64 character in header.logo".to_string()),
        };
        vals.push(v);
    }
    if vals.len() % 4 == 1 {
        return Err("bad_request: invalid base64 length in header.logo".to_string());
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    let mut i = 0;
    while i < vals.len() {
        let b0 = vals[i];
        let b1 = vals[i + 1];
        out.push((b0 << 2) | (b1 >> 4));
        if i + 2 < vals.len() {
            let b2 = vals[i + 2];
            out.push((b1 << 4) | (b2 >> 2));
            if i + 3 < vals.len() {
                let b3 = vals[i + 3];
                out.push((b2 << 6) | b3);
            }
        }
        i += 4;
    }
    Ok(out)
}

/// Decode a `header.logo` string: `data:image/...;base64,...` or raw base64.
fn decode_logo_str(raw: &str) -> Result<Vec<u8>, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(Vec::new());
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Err(
            "bad_request: header.logo URL must be converted to PNG/JPEG bytes by client runtime before calling plugin.wasm"
                .to_string(),
        );
    }
    if lower.starts_with("data:") {
        let Some(comma) = s.find(',') else {
            return Err("bad_request: malformed data URI in header.logo".to_string());
        };
        let meta = s[5..comma].to_ascii_lowercase();
        let payload = &s[comma + 1..];
        if !meta.ends_with(";base64") {
            return Err(
                "bad_request: header.logo data URI must use ;base64 encoding".to_string(),
            );
        }
        return decode_base64_str(payload);
    }
    decode_base64_str(s)
}

/// Minimal JPEG header parser to extract pixel dimensions & color space for PDF DCTDecode embedding.
fn parse_jpeg(data: &[u8]) -> Option<EmbeddedImage> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 9 < data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let marker = data[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if i + 2 > data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > data.len() {
            break;
        }
        // SOF0, SOF1, SOF2
        if matches!(marker, 0xC0 | 0xC1 | 0xC2) && seg_len >= 8 {
            let h = u16::from_be_bytes([data[i + 3], data[i + 4]]) as u32;
            let w = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            let comps = data[i + 7];
            let cs = match comps {
                1 => "/DeviceGray",
                4 => "/DeviceCMYK",
                _ => "/DeviceRGB",
            };
            if w > 0 && h > 0 && w <= MAX_LOGO_DIM && h <= MAX_LOGO_DIM {
                return Some(EmbeddedImage {
                    width: w,
                    height: h,
                    color_space: cs,
                    filter: "/DCTDecode",
                    bytes: data.to_vec(),
                    smask_zlib: None,
                });
            }
        }
        i += seg_len;
    }
    None
}

fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let a = a as i32;
    let b = b as i32;
    let c = c as i32;
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

fn unfilter_scanline(filter: u8, raw: &[u8], prev: &[u8], bpp: usize, out: &mut [u8]) -> Result<(), String> {
    if raw.len() != out.len() || prev.len() != out.len() {
        return Err("bad_request: corrupt PNG scanline length".to_string());
    }
    match filter {
        0 => out.copy_from_slice(raw),
        1 => {
            for i in 0..raw.len() {
                let a = if i >= bpp { out[i - bpp] } else { 0 };
                out[i] = raw[i].wrapping_add(a);
            }
        }
        2 => {
            for i in 0..raw.len() {
                out[i] = raw[i].wrapping_add(prev[i]);
            }
        }
        3 => {
            for i in 0..raw.len() {
                let a = if i >= bpp { out[i - bpp] } else { 0 } as u16;
                let b = prev[i] as u16;
                out[i] = raw[i].wrapping_add(((a + b) / 2) as u8);
            }
        }
        4 => {
            for i in 0..raw.len() {
                let a = if i >= bpp { out[i - bpp] } else { 0 };
                let b = prev[i];
                let c = if i >= bpp { prev[i - bpp] } else { 0 };
                out[i] = raw[i].wrapping_add(paeth_predictor(a, b, c));
            }
        }
        other => return Err(format!("bad_request: unsupported PNG filter {other}")),
    }
    Ok(())
}

fn read_png_sample(row: &[u8], sample_idx: usize, bit_depth: u8) -> (u16, u8) {
    match bit_depth {
        1 => {
            let v = ((row[sample_idx / 8] >> (7 - (sample_idx % 8))) & 0x01) as u16;
            (v, (v * 255) as u8)
        }
        2 => {
            let v = ((row[sample_idx / 4] >> (6 - 2 * (sample_idx % 4))) & 0x03) as u16;
            (v, (v * 85) as u8)
        }
        4 => {
            let v = ((row[sample_idx / 2] >> (4 - 4 * (sample_idx % 2))) & 0x0F) as u16;
            (v, (v * 17) as u8)
        }
        8 => {
            let v = row[sample_idx];
            (v as u16, v)
        }
        16 => {
            let off = sample_idx * 2;
            let raw16 = u16::from_be_bytes([row[off], row[off + 1]]);
            (raw16, (raw16 >> 8) as u8)
        }
        _ => (0, 0),
    }
}

/// Pure-Rust PNG decoder producing PDF-ready FlateDecode RGB bytes and optional FlateDecode SMask alpha.
/// If `flatten_bg` is `Some(rgb)`, alpha is composited onto that background color instead of emitting `/SMask`.
fn parse_png(data: &[u8], flatten_bg: Option<Rgb>) -> Result<EmbeddedImage, String> {
    if !data.starts_with(&PNG_SIG) {
        return Err("bad_request: invalid PNG signature".to_string());
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut seen_ihdr = false;
    let mut plte: Vec<u8> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat: Vec<u8> = Vec::new();

    while pos + 8 <= data.len() {
        let len = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let ctype = &data[pos + 4..pos + 8];
        pos += 8;
        if pos + len + 4 > data.len() {
            return Err("bad_request: truncated PNG chunk".to_string());
        }
        let chunk = &data[pos..pos + len];
        pos += len + 4; // skip CRC

        match ctype {
            b"IHDR" => {
                if chunk.len() < 13 {
                    return Err("bad_request: invalid PNG IHDR chunk".to_string());
                }
                width = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                height = u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                bit_depth = chunk[8];
                color_type = chunk[9];
                let compression = chunk[10];
                let filter_method = chunk[11];
                interlace = chunk[12];
                if width == 0 || height == 0 || width > MAX_LOGO_DIM || height > MAX_LOGO_DIM {
                    return Err(format!("bad_request: invalid PNG dimensions {width}x{height}"));
                }
                if compression != 0 || filter_method != 0 {
                    return Err("bad_request: unsupported PNG compression or filter method".to_string());
                }
                if interlace > 1 {
                    return Err("bad_request: unsupported PNG interlace method".to_string());
                }
                seen_ihdr = true;
            }
            b"PLTE" => plte.extend_from_slice(chunk),
            b"tRNS" => trns.extend_from_slice(chunk),
            b"IDAT" => idat.extend_from_slice(chunk),
            b"IEND" => break,
            _ => {}
        }
    }

    if !seen_ihdr || idat.is_empty() {
        return Err("bad_request: incomplete PNG stream".to_string());
    }

    let valid_combo = match color_type {
        0 => matches!(bit_depth, 1 | 2 | 4 | 8 | 16),
        2 | 4 | 6 => matches!(bit_depth, 8 | 16),
        3 => matches!(bit_depth, 1 | 2 | 4 | 8),
        _ => false,
    };
    if !valid_combo {
        return Err(format!(
            "bad_request: unsupported PNG color_type={color_type} bit_depth={bit_depth}"
        ));
    }
    let channels: usize = match color_type {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => unreachable!(),
    };
    if color_type == 3 && plte.len() < 3 {
        return Err("bad_request: indexed PNG missing PLTE palette".to_string());
    }

    let inflated = decompress_to_vec_zlib_with_limit(&idat, MAX_PNG_INFLATE_BYTES)
        .map_err(|e| format!("bad_request: failed to decompress PNG IDAT: {e:?}"))?;

    let w = width as usize;
    let h = height as usize;
    let pixel_count = w
        .checked_mul(h)
        .ok_or_else(|| "bad_request: PNG dimensions overflow".to_string())?;
    let mut rgb = vec![255u8; pixel_count * 3];
    let mut alpha = vec![255u8; pixel_count];
    let mut has_transparency = false;

    let trns_gray: Option<u16> = if color_type == 0 && trns.len() >= 2 {
        Some(u16::from_be_bytes([trns[0], trns[1]]))
    } else {
        None
    };
    let trns_rgb: Option<(u16, u16, u16)> = if color_type == 2 && trns.len() >= 6 {
        Some((
            u16::from_be_bytes([trns[0], trns[1]]),
            u16::from_be_bytes([trns[2], trns[3]]),
            u16::from_be_bytes([trns[4], trns[5]]),
        ))
    } else {
        None
    };

    let bpp = ((bit_depth as usize * channels) + 7) / 8;
    let mut decode_row_pixels = |row: &[u8], pass_w: usize, x_start: usize, x_step: usize, dst_y: usize| {
        for px in 0..pass_w {
            let (r, g, b, a) = match color_type {
                0 => {
                    let (raw_g, g8) = read_png_sample(row, px, bit_depth);
                    let a8 = if trns_gray == Some(raw_g) { 0 } else { 255 };
                    (g8, g8, g8, a8)
                }
                2 => {
                    let base = px * 3;
                    let (rr, r8) = read_png_sample(row, base, bit_depth);
                    let (rg, g8) = read_png_sample(row, base + 1, bit_depth);
                    let (rb, b8) = read_png_sample(row, base + 2, bit_depth);
                    let a8 = if trns_rgb == Some((rr, rg, rb)) { 0 } else { 255 };
                    (r8, g8, b8, a8)
                }
                3 => {
                    let (idx_u16, _) = read_png_sample(row, px, bit_depth);
                    let idx = idx_u16 as usize;
                    let po = idx * 3;
                    let (r8, g8, b8) = if po + 2 < plte.len() {
                        (plte[po], plte[po + 1], plte[po + 2])
                    } else {
                        (0, 0, 0)
                    };
                    let a8 = trns.get(idx).copied().unwrap_or(255);
                    (r8, g8, b8, a8)
                }
                4 => {
                    let base = px * 2;
                    let (_, g8) = read_png_sample(row, base, bit_depth);
                    let (_, a8) = read_png_sample(row, base + 1, bit_depth);
                    (g8, g8, g8, a8)
                }
                6 => {
                    let base = px * 4;
                    let (_, r8) = read_png_sample(row, base, bit_depth);
                    let (_, g8) = read_png_sample(row, base + 1, bit_depth);
                    let (_, b8) = read_png_sample(row, base + 2, bit_depth);
                    let (_, a8) = read_png_sample(row, base + 3, bit_depth);
                    (r8, g8, b8, a8)
                }
                _ => (0, 0, 0, 255),
            };
            let dx = x_start + px * x_step;
            let p_idx = dst_y * w + dx;
            let o_idx = p_idx * 3;
            rgb[o_idx] = r;
            rgb[o_idx + 1] = g;
            rgb[o_idx + 2] = b;
            alpha[p_idx] = a;
            if a < 255 {
                has_transparency = true;
            }
        }
    };

    let mut cursor = 0usize;
    if interlace == 0 {
        let row_bytes = (w * bit_depth as usize * channels + 7) / 8;
        let mut prev = vec![0u8; row_bytes];
        let mut cur = vec![0u8; row_bytes];
        for y in 0..h {
            if cursor + 1 + row_bytes > inflated.len() {
                return Err("bad_request: truncated PNG image data".to_string());
            }
            let filter = inflated[cursor];
            let raw = &inflated[cursor + 1..cursor + 1 + row_bytes];
            cursor += 1 + row_bytes;
            unfilter_scanline(filter, raw, &prev, bpp, &mut cur)?;
            decode_row_pixels(&cur, w, 0, 1, y);
            std::mem::swap(&mut prev, &mut cur);
        }
    } else {
        const X_START: [usize; 7] = [0, 4, 0, 2, 0, 1, 0];
        const Y_START: [usize; 7] = [0, 0, 4, 0, 2, 0, 1];
        const X_STEP: [usize; 7] = [8, 8, 4, 4, 2, 2, 1];
        const Y_STEP: [usize; 7] = [8, 8, 8, 4, 4, 2, 2];
        for pass in 0..7 {
            if X_START[pass] >= w || Y_START[pass] >= h {
                continue;
            }
            let pass_w = (w - X_START[pass] + X_STEP[pass] - 1) / X_STEP[pass];
            let pass_h = (h - Y_START[pass] + Y_STEP[pass] - 1) / Y_STEP[pass];
            let row_bytes = (pass_w * bit_depth as usize * channels + 7) / 8;
            let mut prev = vec![0u8; row_bytes];
            let mut cur = vec![0u8; row_bytes];
            for py in 0..pass_h {
                if cursor + 1 + row_bytes > inflated.len() {
                    return Err("bad_request: truncated interlaced PNG image data".to_string());
                }
                let filter = inflated[cursor];
                let raw = &inflated[cursor + 1..cursor + 1 + row_bytes];
                cursor += 1 + row_bytes;
                unfilter_scanline(filter, raw, &prev, bpp, &mut cur)?;
                let dy = Y_START[pass] + py * Y_STEP[pass];
                decode_row_pixels(&cur, pass_w, X_START[pass], X_STEP[pass], dy);
                std::mem::swap(&mut prev, &mut cur);
            }
        }
    }

    let smask_zlib = if has_transparency {
        if let Some(bg) = flatten_bg {
            let br = (bg.r * 255.0).round().clamp(0.0, 255.0);
            let bg_c = (bg.g * 255.0).round().clamp(0.0, 255.0);
            let bb = (bg.b * 255.0).round().clamp(0.0, 255.0);
            for p in 0..pixel_count {
                let a = (alpha[p] as f64) / 255.0;
                let inv = 1.0 - a;
                let o = p * 3;
                rgb[o] = ((rgb[o] as f64) * a + br * inv).round().clamp(0.0, 255.0) as u8;
                rgb[o + 1] = ((rgb[o + 1] as f64) * a + bg_c * inv).round().clamp(0.0, 255.0) as u8;
                rgb[o + 2] = ((rgb[o + 2] as f64) * a + bb * inv).round().clamp(0.0, 255.0) as u8;
            }
            None
        } else {
            Some(compress_to_vec_zlib(&alpha, 6))
        }
    } else {
        None
    };

    let bytes = compress_to_vec_zlib(&rgb, 6);
    Ok(EmbeddedImage {
        width,
        height,
        color_space: "/DeviceRGB",
        filter: "/FlateDecode",
        bytes,
        smask_zlib,
    })
}

fn parse_image(data: &[u8], flatten_bg: Option<Rgb>) -> Result<EmbeddedImage, String> {
    if data.starts_with(&PNG_SIG) {
        return parse_png(data, flatten_bg);
    }
    if data.len() >= 4 && data[0] == 0xFF && data[1] == 0xD8 {
        return parse_jpeg(data)
            .ok_or_else(|| "bad_request: invalid or unsupported JPEG in header.logo".to_string());
    }
    Err("bad_request: unsupported header.logo format (expected PNG or JPEG)".to_string())
}

fn draw_text_styled(
    buf: &mut String,
    text: &str,
    x: f64,
    y: f64,
    size: f64,
    bold: bool,
    mono: bool,
    color: Rgb,
) {
    let font = if mono {
        "/F3"
    } else if bold {
        "/F2"
    } else {
        "/F1"
    };
    buf.push_str(&format!(
        "q {} BT {} {:.1} Tf {:.2} {:.2} Td ({}) Tj ET Q\n",
        color.fill_cmd(),
        font,
        size,
        x,
        y,
        pdf_escape_winansi(text)
    ));
}

fn draw_text(
    buf: &mut String,
    text: &str,
    x: f64,
    y: f64,
    size: f64,
    bold: bool,
    color: Rgb,
) {
    draw_text_styled(buf, text, x, y, size, bold, false, color);
}

fn parse_qr_ecc(raw: Option<&str>) -> QrCodeEcc {
    match raw.unwrap_or("M").trim().to_ascii_uppercase().as_str() {
        "L" => QrCodeEcc::Low,
        "Q" => QrCodeEcc::Quartile,
        "H" => QrCodeEcc::High,
        _ => QrCodeEcc::Medium,
    }
}

/// Draw a 100% vector QR code directly into the PDF content stream using `x y w h re f` rectangles.
/// Includes a crisp white quiet-zone background and merges horizontally adjacent dark modules per row.
fn draw_qr_vector(
    buf: &mut String,
    data: &str,
    x: f64,
    y: f64,
    size: f64,
    ecc: QrCodeEcc,
    quiet_modules: u32,
) -> Result<(), String> {
    let qr = QrCode::encode_text(data, ecc)
        .map_err(|e| format!("bad_request: failed to encode QR code: {e:?}"))?;
    let modules = qr.size();
    let qz = quiet_modules.clamp(2, 8) as i32;
    let total_modules = modules + 2 * qz;
    let mod_size = size / (total_modules as f64);

    // Crisp white quiet-zone + QR backing
    buf.push_str(&format!(
        "q 1.000 1.000 1.000 rg {x:.2} {y:.2} {size:.2} {size:.2} re f\n"
    ));
    // Pure black dark modules drawn as vector rectangles (`x y w h re f`)
    buf.push_str("0.000 0.000 0.000 rg\n");
    for row in 0..modules {
        let py = y + ((total_modules - qz - 1 - row) as f64) * mod_size;
        let mut col = 0;
        while col < modules {
            if !qr.get_module(col, row) {
                col += 1;
                continue;
            }
            let start_col = col;
            while col < modules && qr.get_module(col, row) {
                col += 1;
            }
            let run_len = col - start_col;
            let px = x + ((qz + start_col) as f64) * mod_size;
            let rw = (run_len as f64) * mod_size;
            buf.push_str(&format!("{px:.3} {py:.3} {rw:.3} {mod_size:.3} re f\n"));
        }
    }
    buf.push_str("Q\n");
    Ok(())
}

fn draw_text_aligned(
    buf: &mut String,
    text: &str,
    x: f64,
    width: f64,
    y: f64,
    size: f64,
    bold: bool,
    color: Rgb,
    align: &str,
) {
    let tw = measure_text(text, size, bold);
    let draw_x = match align {
        "right" => x + (width - tw).max(0.0),
        "center" => x + ((width - tw) / 2.0).max(0.0),
        _ => x,
    };
    draw_text(buf, text, draw_x, y, size, bold, color);
}

fn draw_rect(
    buf: &mut String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    fill: Option<Rgb>,
    stroke: Option<(Rgb, f64)>,
) {
    buf.push_str("q ");
    if let Some(fc) = fill {
        buf.push_str(&format!("{} ", fc.fill_cmd()));
    }
    if let Some((sc, lw)) = stroke {
        buf.push_str(&format!("{} {:.2} w ", sc.stroke_cmd(), lw));
    }
    let op = match (fill.is_some(), stroke.is_some()) {
        (true, true) => "B",
        (true, false) => "f",
        (false, true) => "S",
        (false, false) => "n",
    };
    buf.push_str(&format!("{x:.2} {y:.2} {w:.2} {h:.2} re {op} Q\n"));
}

fn draw_rounded_rect_corners(
    buf: &mut String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
    round_tl: bool,
    round_tr: bool,
    round_br: bool,
    round_bl: bool,
    fill: Option<Rgb>,
    stroke: Option<(Rgb, f64)>,
) {
    let r = r.max(0.0).min(w / 2.0).min(h / 2.0);
    if r <= 0.01 || (!round_tl && !round_tr && !round_br && !round_bl) {
        draw_rect(buf, x, y, w, h, fill, stroke);
        return;
    }
    const K: f64 = 0.552_284_749_8;
    let c = r * K;
    let x1 = x + w;
    let y1 = y + h;
    let rtl = if round_tl { r } else { 0.0 };
    let rtr = if round_tr { r } else { 0.0 };
    let rbr = if round_br { r } else { 0.0 };
    let rbl = if round_bl { r } else { 0.0 };

    buf.push_str("q ");
    if let Some(fc) = fill {
        buf.push_str(&format!("{} ", fc.fill_cmd()));
    }
    if let Some((sc, lw)) = stroke {
        buf.push_str(&format!("{} {:.2} w ", sc.stroke_cmd(), lw));
    }
    // Trace counter-clockwise starting after bottom-left corner
    buf.push_str(&format!("{:.2} {:.2} m ", x + rbl, y));
    buf.push_str(&format!("{:.2} {:.2} l ", x1 - rbr, y));
    if rbr > 0.0 {
        buf.push_str(&format!(
            "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c ",
            x1 - rbr + c,
            y,
            x1,
            y + rbr - c,
            x1,
            y + rbr
        ));
    }
    buf.push_str(&format!("{:.2} {:.2} l ", x1, y1 - rtr));
    if rtr > 0.0 {
        buf.push_str(&format!(
            "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c ",
            x1,
            y1 - rtr + c,
            x1 - rtr + c,
            y1,
            x1 - rtr,
            y1
        ));
    }
    buf.push_str(&format!("{:.2} {:.2} l ", x + rtl, y1));
    if rtl > 0.0 {
        buf.push_str(&format!(
            "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c ",
            x + rtl - c,
            y1,
            x,
            y1 - rtl + c,
            x,
            y1 - rtl
        ));
    }
    buf.push_str(&format!("{:.2} {:.2} l ", x, y + rbl));
    if rbl > 0.0 {
        buf.push_str(&format!(
            "{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c ",
            x,
            y + rbl - c,
            x + rbl - c,
            y,
            x + rbl,
            y
        ));
    }
    let op = match (fill.is_some(), stroke.is_some()) {
        (true, true) => "b",
        (true, false) => "f",
        (false, true) => "s",
        (false, false) => "n",
    };
    buf.push_str(&format!("{op} Q\n"));
}

fn draw_rounded_rect(
    buf: &mut String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
    fill: Option<Rgb>,
    stroke: Option<(Rgb, f64)>,
) {
    draw_rounded_rect_corners(buf, x, y, w, h, r, true, true, true, true, fill, stroke);
}

fn block_radius(bobj: &serde_json::Map<String, Value>) -> f64 {
    bobj.get("radius")
        .or_else(|| bobj.get("r"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .max(0.0)
}

fn draw_line(buf: &mut String, x1: f64, y1: f64, x2: f64, y2: f64, color: Rgb, lw: f64) {
    buf.push_str(&format!(
        "q {} {:.2} w {x1:.2} {y1:.2} m {x2:.2} {y2:.2} l S Q\n",
        color.stroke_cmd(),
        lw
    ));
}

fn build_pdf_from_pages_with_images(
    page_streams: &[String],
    pw: f64,
    ph: f64,
    logo: Option<&EmbeddedImage>,
) -> Vec<u8> {
    // Object layout:
    // 1: Catalog
    // 2: Pages
    // 3: Font Helvetica (WinAnsiEncoding)
    // 4: Font Helvetica-Bold (WinAnsiEncoding)
    // Optional 5: Image XObject (/Im1) if logo present
    // Optional 6: SMask Image XObject (/DeviceGray FlateDecode) if logo has alpha
    // Next: Font Courier (/F3, WinAnsiEncoding) for monospaced fiscal seals/hashes
    // Pages follow immediately after base objects.
    let n = page_streams.len().max(1);
    let img_obj_id = if logo.is_some() { Some(5usize) } else { None };
    let has_smask = logo.and_then(|l| l.smask_zlib.as_ref()).is_some();
    let smask_obj_id = if has_smask { Some(6usize) } else { None };
    let courier_obj_id = match (img_obj_id, smask_obj_id) {
        (Some(_), Some(_)) => 7usize,
        (Some(_), None) => 6usize,
        _ => 5usize,
    };
    let first_page_id = courier_obj_id + 1;
    let kids: Vec<String> = (0..n)
        .map(|i| format!("{} 0 R", first_page_id + 2 * i))
        .collect();

    let mut objects: Vec<Vec<u8>> = Vec::new();
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.push(
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            n
        )
        .into_bytes(),
    );
    objects.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    objects.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );

    if let Some(img) = logo {
        let smask_entry = if let Some(sid) = smask_obj_id {
            format!(" /SMask {sid} 0 R")
        } else {
            String::new()
        };
        let mut obj = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {} /BitsPerComponent 8 /Filter {}{} /Length {} >>\nstream\n",
            img.width,
            img.height,
            img.color_space,
            img.filter,
            smask_entry,
            img.bytes.len()
        )
        .into_bytes();
        obj.extend_from_slice(&img.bytes);
        obj.extend_from_slice(b"\nendstream");
        objects.push(obj);

        if let Some(ref smask_bytes) = img.smask_zlib {
            let mut smask_obj = format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>\nstream\n",
                img.width,
                img.height,
                smask_bytes.len()
            )
            .into_bytes();
            smask_obj.extend_from_slice(smask_bytes);
            smask_obj.extend_from_slice(b"\nendstream");
            objects.push(smask_obj);
        }
    }

    objects.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );

    let xobj_res = if let Some(id) = img_obj_id {
        format!(" /XObject << /Im1 {id} 0 R >>")
    } else {
        String::new()
    };

    for (i, stream) in page_streams.iter().enumerate() {
        let content_id = first_page_id + 2 * i + 1;
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.0} {ph:.0}] /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 {courier_obj_id} 0 R >>{xobj_res} >> /Contents {content_id} 0 R >>"
            )
            .into_bytes(),
        );
        objects.push(
            format!(
                "<< /Length {} >>\nstream\n{}\nendstream",
                stream.len(),
                stream
            )
            .into_bytes(),
        );
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = Vec::with_capacity(objects.len() + 1);
    offsets.push(0usize);
    for (idx, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        let obj_num = idx + 1;
        out.extend_from_slice(format!("{obj_num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref_pos = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for off in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn build_pdf_from_pages(page_streams: &[String], pw: f64, ph: f64) -> Vec<u8> {
    build_pdf_from_pages_with_images(page_streams, pw, ph, None)
}

fn build_text_pdf(title: &str, lines: &[String], pw: f64, ph: f64) -> Vec<u8> {
    let margin = 50.0;
    let line_h = 16.0;
    let mut pages = Vec::new();
    let mut cur = String::new();
    let mut y = ph - margin;

    cur.push_str(&format!(
        "BT /F2 16 Tf {margin:.1} {y:.1} Td ({}) Tj ET\n",
        pdf_escape_winansi(title)
    ));
    y -= 28.0;

    for line in lines {
        if y < margin {
            pages.push(cur);
            cur = String::new();
            y = ph - margin;
        }
        cur.push_str(&format!(
            "BT /F1 11 Tf {margin:.1} {y:.1} Td ({}) Tj ET\n",
            pdf_escape_winansi(line)
        ));
        y -= line_h;
    }
    pages.push(cur);
    build_pdf_from_pages(&pages, pw, ph)
}

fn build_table_pdf(
    title: &str,
    headers: &[String],
    rows: &[Vec<String>],
    footer: Option<&str>,
) -> Vec<u8> {
    let (pw, ph) = (612.0, 792.0);
    let margin = 40.0;
    let usable_w = pw - 2.0 * margin;
    let col_count = headers.len().max(1);
    let col_w = usable_w / (col_count as f64);
    let row_h = 18.0;

    let mut pages = Vec::new();
    let mut cur = String::new();
    let mut y = ph - margin;

    let write_header = |buf: &mut String, y_pos: &mut f64| {
        buf.push_str(&format!(
            "BT /F2 15 Tf {margin:.1} {:.1} Td ({}) Tj ET\n",
            *y_pos,
            pdf_escape_winansi(title)
        ));
        *y_pos -= 24.0;
        for (c, h) in headers.iter().enumerate() {
            let x = margin + (c as f64) * col_w;
            buf.push_str(&format!(
                "BT /F2 10 Tf {x:.1} {:.1} Td ({}) Tj ET\n",
                *y_pos,
                pdf_escape_winansi(h)
            ));
        }
        *y_pos -= 6.0;
        buf.push_str(&format!(
            "0.5 w {margin:.1} {:.1} m {:.1} {:.1} l S\n",
            *y_pos,
            pw - margin,
            *y_pos
        ));
        *y_pos -= 14.0;
    };

    write_header(&mut cur, &mut y);
    for row in rows {
        if y < margin + 24.0 {
            pages.push(cur);
            cur = String::new();
            y = ph - margin;
            write_header(&mut cur, &mut y);
        }
        for (c, cell) in row.iter().enumerate().take(col_count) {
            let x = margin + (c as f64) * col_w;
            cur.push_str(&format!(
                "BT /F1 9 Tf {x:.1} {y:.1} Td ({}) Tj ET\n",
                pdf_escape_winansi(cell)
            ));
        }
        y -= row_h;
    }

    if let Some(ft) = footer {
        cur.push_str(&format!(
            "BT /F1 9 Tf {margin:.1} {:.1} Td ({}) Tj ET\n",
            margin - 12.0,
            pdf_escape_winansi(ft)
        ));
    }
    pages.push(cur);
    build_pdf_from_pages(&pages, pw, ph)
}

fn value_as_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn render_structured_document(spec: &serde_json::Map<String, Value>) -> Result<Vec<u8>, String> {
    let page_size = spec
        .get("page_size")
        .and_then(Value::as_str)
        .unwrap_or("A4");
    let (pw, ph) = page_dimensions(page_size);

    let default_margin = spec
        .get("margin")
        .and_then(Value::as_f64)
        .unwrap_or(36.0)
        .clamp(12.0, 120.0);
    let margins_obj = spec.get("margins").and_then(Value::as_object);
    let m_top = margins_obj
        .and_then(|o| o.get("top"))
        .and_then(Value::as_f64)
        .unwrap_or(default_margin);
    let m_right = margins_obj
        .and_then(|o| o.get("right"))
        .and_then(Value::as_f64)
        .unwrap_or(default_margin);
    let m_bottom = margins_obj
        .and_then(|o| o.get("bottom"))
        .and_then(Value::as_f64)
        .unwrap_or(default_margin);
    let m_left = margins_obj
        .and_then(|o| o.get("left"))
        .and_then(Value::as_f64)
        .unwrap_or(default_margin);

    let footer_reserve = if spec.get("footer").is_some() {
        26.0
    } else {
        18.0
    };
    let min_y = m_bottom + footer_reserve;
    let content_w = (pw - m_left - m_right).max(120.0);
    let theme = PdfTheme::from_value(spec.get("theme"));

    // Parse optional logo (PNG with alpha or flattened bg, or JPEG) from `bytes` or `data` (byte array, base64, or data: URI)
    let mut logo_img: Option<EmbeddedImage> = None;
    let mut logo_box_w = 110.0;
    let mut logo_box_h = 44.0;
    if let Some(header_obj) = spec.get("header").and_then(Value::as_object) {
        if let Some(logo_obj) = header_obj.get("logo").and_then(Value::as_object) {
            if let Some(w) = logo_obj.get("w").and_then(Value::as_f64) {
                logo_box_w = w.clamp(16.0, content_w * 0.6);
            }
            if let Some(h) = logo_obj.get("h").and_then(Value::as_f64) {
                logo_box_h = h.clamp(16.0, 140.0);
            }
            let flatten_bg = if let Some(bg_hex) = logo_obj.get("bg").and_then(Value::as_str) {
                Some(Rgb::from_hex(bg_hex, Rgb { r: 1.0, g: 1.0, b: 1.0 }))
            } else if logo_obj.get("flatten").and_then(Value::as_bool) == Some(true) {
                Some(Rgb { r: 1.0, g: 1.0, b: 1.0 })
            } else {
                None
            };

            let raw_bytes: Option<Vec<u8>> = match logo_obj.get("bytes") {
                Some(Value::Array(arr)) if !arr.is_empty() => Some(value_to_bytes(arr)?),
                Some(Value::String(s)) if !s.trim().is_empty() => Some(decode_logo_str(s)?),
                _ => None,
            };

            let raw_bytes = match raw_bytes {
                Some(b) => Some(b),
                None => match logo_obj.get("data") {
                    Some(Value::Array(arr)) if !arr.is_empty() => Some(value_to_bytes(arr)?),
                    Some(Value::String(s)) if !s.trim().is_empty() => Some(decode_logo_str(s)?),
                    _ => None,
                },
            };

            if let Some(bytes) = raw_bytes {
                if !bytes.is_empty() {
                    logo_img = Some(parse_image(&bytes, flatten_bg)?);
                }
            } else if let Some(url) = logo_obj.get("url").and_then(Value::as_str) {
                if !url.trim().is_empty() {
                    return Err(
                        "bad_request: header.logo.url must be converted to PNG/JPEG bytes by client runtime before calling plugin.wasm"
                            .to_string(),
                    );
                }
            }
        }
    }

    let mut pages: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut y = ph - m_top;

    let start_new_page = |pages: &mut Vec<String>, cur: &mut String, y: &mut f64| {
        pages.push(std::mem::take(cur));
        *y = ph - m_top;
        draw_rect(cur, 0.0, ph - 4.0, pw, 4.0, Some(theme.primary), None);
    };

    // Accent bar on page 1
    let accent_bar = spec
        .get("header")
        .and_then(Value::as_object)
        .and_then(|h| h.get("accent_bar"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if accent_bar {
        draw_rect(&mut cur, 0.0, ph - 6.0, pw, 6.0, Some(theme.primary), None);
    }

    // Header (two columns: company left, document metadata right)
    if let Some(header) = spec.get("header").and_then(Value::as_object) {
        let left_w = content_w * 0.56;
        let right_x = m_left + left_w + 16.0;
        let right_w = (content_w - left_w - 16.0).max(80.0);
        let mut ly = y;
        let mut ry = y;

        // Optional logo on top-left (fit: contain)
        if let Some(ref img) = logo_img {
            let scale = (logo_box_w / (img.width as f64)).min(logo_box_h / (img.height as f64));
            let dw = (img.width as f64) * scale;
            let dh = (img.height as f64) * scale;
            let img_y = ly - dh;
            cur.push_str(&format!(
                "q {dw:.2} 0 0 {dh:.2} {m_left:.2} {img_y:.2} cm /Im1 Do Q\n"
            ));
            ly -= dh + 8.0;
        }

        if let Some(left) = header.get("left").and_then(Value::as_object) {
            let title = value_as_str(left.get("title"));
            if !title.is_empty() {
                draw_text(&mut cur, &title, m_left, ly - 14.0, 15.0, true, theme.primary);
                ly -= 20.0;
            }
            let subtitle = value_as_str(left.get("subtitle"));
            if !subtitle.is_empty() {
                draw_text(&mut cur, &subtitle, m_left, ly - 9.0, 9.5, true, theme.secondary);
                ly -= 13.0;
            }
            if let Some(lines) = left.get("lines").and_then(Value::as_array) {
                for l in lines {
                    for wl in wrap_text(&value_as_str(Some(l)), left_w, 8.5, false) {
                        draw_text(&mut cur, &wl, m_left, ly - 8.5, 8.5, false, theme.muted);
                        ly -= 11.5;
                    }
                }
            }
        }

        if let Some(right) = header.get("right").and_then(Value::as_object) {
            let title = value_as_str(right.get("title"));
            if !title.is_empty() {
                draw_text_aligned(
                    &mut cur,
                    &title,
                    right_x,
                    right_w,
                    ry - 14.0,
                    14.0,
                    true,
                    theme.primary,
                    "right",
                );
                ry -= 20.0;
            }
            let subtitle = value_as_str(right.get("subtitle"));
            if !subtitle.is_empty() {
                draw_text_aligned(
                    &mut cur,
                    &subtitle,
                    right_x,
                    right_w,
                    ry - 10.0,
                    10.0,
                    true,
                    theme.accent,
                    "right",
                );
                ry -= 14.0;
            }
            if let Some(items) = right.get("items").and_then(Value::as_array) {
                for item in items {
                    if let Some(o) = item.as_object() {
                        let lbl = value_as_str(o.get("label"));
                        let val = value_as_str(o.get("value"));
                        let line = if lbl.is_empty() {
                            val
                        } else {
                            format!("{lbl}: {val}")
                        };
                        draw_text_aligned(
                            &mut cur,
                            &line,
                            right_x,
                            right_w,
                            ry - 8.5,
                            8.5,
                            false,
                            theme.text,
                            "right",
                        );
                        ry -= 12.0;
                    }
                }
            }
            if let Some(lines) = right.get("lines").and_then(Value::as_array) {
                for l in lines {
                    if let Some(lo) = l.as_object() {
                        let txt = value_as_str(lo.get("text"));
                        if txt.is_empty() {
                            continue;
                        }
                        let is_badge = lo
                            .get("badge")
                            .and_then(Value::as_bool)
                            .unwrap_or(lo.contains_key("bg") || lo.contains_key("radius") || lo.contains_key("r"));
                        let fg_default = if is_badge { theme.accent } else { theme.text };
                        let fg = lo
                            .get("color")
                            .and_then(Value::as_str)
                            .map(|s| Rgb::from_hex(s, fg_default))
                            .unwrap_or(fg_default);
                        if is_badge {
                            let bg = lo
                                .get("bg")
                                .and_then(Value::as_str)
                                .map(|s| Rgb::from_hex(s, theme.accent_soft))
                                .unwrap_or(theme.accent_soft);
                            let radius = lo
                                .get("radius")
                                .or_else(|| lo.get("r"))
                                .and_then(Value::as_f64)
                                .unwrap_or(6.0)
                                .max(0.0);
                            let font_size = 8.2;
                            let pad_x = 8.0;
                            let pill_h = 16.0;
                            let tw = measure_text(&txt, font_size, true);
                            let pill_w = (tw + pad_x * 2.0).min(right_w);
                            let pill_x = right_x + (right_w - pill_w).max(0.0);
                            let pill_y = ry - pill_h;
                            draw_rounded_rect(
                                &mut cur,
                                pill_x,
                                pill_y,
                                pill_w,
                                pill_h,
                                radius,
                                Some(bg),
                                None,
                            );
                            draw_text_aligned(
                                &mut cur,
                                &txt,
                                pill_x + pad_x,
                                (pill_w - pad_x * 2.0).max(8.0),
                                pill_y + 5.0,
                                font_size,
                                true,
                                fg,
                                "center",
                            );
                            ry -= pill_h + 4.0;
                        } else {
                            draw_text_aligned(
                                &mut cur,
                                &txt,
                                right_x,
                                right_w,
                                ry - 8.5,
                                8.5,
                                false,
                                fg,
                                "right",
                            );
                            ry -= 12.0;
                        }
                    } else {
                        draw_text_aligned(
                            &mut cur,
                            &value_as_str(Some(l)),
                            right_x,
                            right_w,
                            ry - 8.5,
                            8.5,
                            false,
                            theme.text,
                            "right",
                        );
                        ry -= 12.0;
                    }
                }
            }
        }

        y = ly.min(ry) - 8.0;
        draw_line(&mut cur, m_left, y, m_left + content_w, y, theme.primary, 1.2);
        y -= 14.0;
    }

    // Blocks
    let blocks = spec
        .get("blocks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    for block in &blocks {
        let Some(bobj) = block.as_object() else {
            continue;
        };
        let btype = bobj.get("type").and_then(Value::as_str).unwrap_or("");
        match btype {
            "spacer" => {
                let h = bobj.get("height").and_then(Value::as_f64).unwrap_or(10.0);
                y -= h.max(0.0);
                if y < min_y {
                    start_new_page(&mut pages, &mut cur, &mut y);
                }
            }
            "kv_grid" => {
                let title = value_as_str(bobj.get("title"));
                let cols = bobj
                    .get("columns")
                    .and_then(Value::as_u64)
                    .unwrap_or(2)
                    .clamp(1, 4) as usize;
                let items: Vec<(String, String)> = bobj
                    .get("items")
                    .or_else(|| bobj.get("pairs"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|it| {
                                let o = it.as_object()?;
                                Some((
                                    value_as_str(o.get("label")),
                                    value_as_str(o.get("value")),
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                let pad = 10.0;
                let row_count = (items.len() + cols - 1) / cols;
                let col_w = (content_w - 2.0 * pad) / (cols as f64);
                let title_h = if title.is_empty() { 0.0 } else { 15.0 };
                let row_h = 24.0;
                let card_h = pad * 2.0 + title_h + (row_count as f64) * row_h;

                let radius = block_radius(bobj);
                if y - card_h < min_y {
                    start_new_page(&mut pages, &mut cur, &mut y);
                }
                let card_y = y - card_h;
                draw_rounded_rect(
                    &mut cur,
                    m_left,
                    card_y,
                    content_w,
                    card_h,
                    radius,
                    Some(theme.card_bg),
                    Some((theme.border, 0.7)),
                );

                let mut cy = y - pad;
                if !title.is_empty() {
                    draw_text(
                        &mut cur,
                        &title.to_uppercase(),
                        m_left + pad,
                        cy - 9.0,
                        8.5,
                        true,
                        theme.primary,
                    );
                    cy -= title_h;
                }
                for (idx, (lbl, val)) in items.iter().enumerate() {
                    let r = idx / cols;
                    let c = idx % cols;
                    let x = m_left + pad + (c as f64) * col_w;
                    let iy = cy - (r as f64) * row_h;
                    draw_text(&mut cur, lbl, x, iy - 7.5, 7.5, true, theme.muted);
                    let wrapped = wrap_text(val, col_w - 8.0, 8.5, false);
                    let display = wrapped.first().map(|s| s.as_str()).unwrap_or("");
                    draw_text(&mut cur, display, x, iy - 17.5, 8.5, false, theme.text);
                }
                y = card_y - 12.0;
            }
            "table" => {
                let title = value_as_str(bobj.get("title"));
                let header_bg = bobj
                    .get("header_bg")
                    .and_then(Value::as_str)
                    .map(|s| Rgb::from_hex(s, theme.header_bg))
                    .unwrap_or(theme.header_bg);
                let header_text = bobj
                    .get("header_text")
                    .and_then(Value::as_str)
                    .map(|s| Rgb::from_hex(s, theme.header_text))
                    .unwrap_or(theme.header_text);
                let zebra = bobj.get("zebra").and_then(Value::as_bool).unwrap_or(true);
                let radius = block_radius(bobj);

                // Parse columns from `columns` array or shorthand `headers`/`widths`/`aligns`
                let mut col_labels: Vec<String> = Vec::new();
                let mut col_weights: Vec<f64> = Vec::new();
                let mut col_aligns: Vec<String> = Vec::new();
                if let Some(cols) = bobj.get("columns").and_then(Value::as_array) {
                    for c in cols {
                        if let Some(co) = c.as_object() {
                            col_labels.push(value_as_str(co.get("label")));
                            col_weights.push(
                                co.get("width_pct")
                                    .or_else(|| co.get("width"))
                                    .and_then(Value::as_f64)
                                    .unwrap_or(1.0)
                                    .max(0.1),
                            );
                            col_aligns.push(
                                co.get("align")
                                    .and_then(Value::as_str)
                                    .unwrap_or("left")
                                    .to_ascii_lowercase(),
                            );
                        } else if let Some(s) = c.as_str() {
                            col_labels.push(s.to_string());
                            col_weights.push(1.0);
                            col_aligns.push("left".to_string());
                        }
                    }
                } else if let Some(hdrs) = bobj.get("headers").and_then(Value::as_array) {
                    let widths = bobj.get("widths").and_then(Value::as_array);
                    let aligns = bobj.get("aligns").and_then(Value::as_array);
                    for (i, h) in hdrs.iter().enumerate() {
                        col_labels.push(value_as_str(Some(h)));
                        col_weights.push(
                            widths
                                .and_then(|w| w.get(i))
                                .and_then(Value::as_f64)
                                .unwrap_or(1.0)
                                .max(0.1),
                        );
                        col_aligns.push(
                            aligns
                                .and_then(|a| a.get(i))
                                .and_then(Value::as_str)
                                .unwrap_or("left")
                                .to_ascii_lowercase(),
                        );
                    }
                }
                if col_labels.is_empty() {
                    continue;
                }
                let weight_sum: f64 = col_weights.iter().sum();
                let col_widths: Vec<f64> = col_weights
                    .iter()
                    .map(|w| content_w * (*w / weight_sum))
                    .collect();

                let rows = bobj
                    .get("rows")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let header_round_bottom = rows.is_empty();

                let draw_table_header = |buf: &mut String, y_pos: &mut f64| {
                    let hh = 22.0;
                    draw_rounded_rect_corners(
                        buf,
                        m_left,
                        *y_pos - hh,
                        content_w,
                        hh,
                        radius,
                        true,
                        true,
                        header_round_bottom,
                        header_round_bottom,
                        Some(header_bg),
                        None,
                    );
                    let mut cx = m_left;
                    for (i, lbl) in col_labels.iter().enumerate() {
                        let cw = col_widths[i];
                        draw_text_aligned(
                            buf,
                            lbl,
                            cx + 5.0,
                            (cw - 10.0).max(8.0),
                            *y_pos - 14.0,
                            8.2,
                            true,
                            header_text,
                            &col_aligns[i],
                        );
                        cx += cw;
                    }
                    *y_pos -= hh;
                };

                if !title.is_empty() {
                    if y - 38.0 < min_y {
                        start_new_page(&mut pages, &mut cur, &mut y);
                    }
                    draw_text(&mut cur, &title, m_left, y - 10.0, 10.0, true, theme.primary);
                    y -= 16.0;
                }
                if y - 40.0 < min_y {
                    start_new_page(&mut pages, &mut cur, &mut y);
                }
                let mut seg_top_y = y;
                draw_table_header(&mut cur, &mut y);

                let font_size = 8.2;
                let line_h = 10.8;
                let cell_pad_y = 5.0;

                for (r_idx, r_val) in rows.iter().enumerate() {
                    let cells = r_val.as_array().cloned().unwrap_or_default();
                    let mut wrapped_cells: Vec<Vec<String>> = Vec::with_capacity(col_labels.len());
                    let mut max_lines = 1usize;
                    for (c_idx, cw) in col_widths.iter().enumerate() {
                        let raw = value_as_str(cells.get(c_idx));
                        let lines = wrap_text(&raw, (cw - 10.0).max(12.0), font_size, false);
                        max_lines = max_lines.max(lines.len());
                        wrapped_cells.push(lines);
                    }
                    let row_h = (max_lines as f64) * line_h + cell_pad_y * 2.0;

                    if y - row_h < min_y {
                        if radius > 0.01 && seg_top_y > y {
                            draw_rounded_rect(
                                &mut cur,
                                m_left,
                                y,
                                content_w,
                                seg_top_y - y,
                                radius,
                                None,
                                Some((theme.border, 0.6)),
                            );
                        }
                        start_new_page(&mut pages, &mut cur, &mut y);
                        seg_top_y = y;
                        draw_table_header(&mut cur, &mut y);
                    }

                    let row_y = y - row_h;
                    let is_last_overall = r_idx + 1 == rows.len();
                    let fill = if zebra && r_idx % 2 == 1 {
                        Some(theme.row_alt_bg)
                    } else {
                        None
                    };
                    if fill.is_some() {
                        draw_rounded_rect_corners(
                            &mut cur,
                            m_left,
                            row_y,
                            content_w,
                            row_h,
                            radius,
                            false,
                            false,
                            is_last_overall,
                            is_last_overall,
                            fill,
                            None,
                        );
                    }
                    if !(is_last_overall && radius > 0.01) {
                        draw_line(&mut cur, m_left, row_y, m_left + content_w, row_y, theme.border, 0.5);
                    }

                    let mut cx = m_left;
                    for (c_idx, lines) in wrapped_cells.iter().enumerate() {
                        let cw = col_widths[c_idx];
                        for (l_idx, line) in lines.iter().enumerate() {
                            let ly = y - cell_pad_y - ((l_idx + 1) as f64) * line_h + 2.5;
                            draw_text_aligned(
                                &mut cur,
                                line,
                                cx + 5.0,
                                (cw - 10.0).max(8.0),
                                ly,
                                font_size,
                                false,
                                theme.text,
                                &col_aligns[c_idx],
                            );
                        }
                        cx += cw;
                    }
                    y = row_y;
                }
                if radius > 0.01 && seg_top_y > y {
                    draw_rounded_rect(
                        &mut cur,
                        m_left,
                        y,
                        content_w,
                        seg_top_y - y,
                        radius,
                        None,
                        Some((theme.border, 0.6)),
                    );
                }
                y -= 12.0;
            }
            "totals" => {
                let items = bobj
                    .get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if items.is_empty() {
                    continue;
                }
                let radius = bobj
                    .get("radius")
                    .or_else(|| bobj.get("r"))
                    .and_then(Value::as_f64)
                    .unwrap_or(6.0)
                    .max(0.0);
                let box_bg = bobj
                    .get("bg")
                    .and_then(Value::as_str)
                    .map(|s| Rgb::from_hex(s, theme.accent_soft))
                    .unwrap_or(theme.accent_soft);
                let box_w = (content_w * 0.44).clamp(180.0, 260.0);
                let box_x = m_left + content_w - box_w;
                let pad_x = 10.0;
                let pad_y = 6.0;
                let row_h = 18.0;
                let box_h = (items.len() as f64) * row_h + pad_y * 2.0;
                if y - box_h < min_y {
                    start_new_page(&mut pages, &mut cur, &mut y);
                }

                let box_y = y - box_h;
                draw_rounded_rect(
                    &mut cur,
                    box_x,
                    box_y,
                    box_w,
                    box_h,
                    radius,
                    Some(box_bg),
                    None,
                );

                let mut cur_y = y - pad_y;
                for (idx, it) in items.iter().enumerate() {
                    let Some(io) = it.as_object() else {
                        continue;
                    };
                    let lbl = value_as_str(io.get("label"));
                    let val = value_as_str(io.get("value"));
                    let bold = io.get("bold").and_then(Value::as_bool).unwrap_or(false);
                    let highlight = io.get("highlight").and_then(Value::as_bool).unwrap_or(false);
                    let muted = io.get("muted").and_then(Value::as_bool).unwrap_or(false);

                    let ry = cur_y - row_h;
                    if highlight {
                        if idx > 0 {
                            draw_line(
                                &mut cur,
                                box_x + pad_x,
                                cur_y,
                                box_x + box_w - pad_x,
                                cur_y,
                                theme.border,
                                0.7,
                            );
                        }
                        draw_text(&mut cur, &lbl, box_x + pad_x, ry + 5.0, 10.0, true, theme.accent);
                        draw_text_aligned(
                            &mut cur,
                            &val,
                            box_x + pad_x,
                            box_w - pad_x * 2.0,
                            ry + 5.0,
                            10.0,
                            true,
                            theme.accent,
                            "right",
                        );
                    } else {
                        let color = if muted { theme.muted } else { theme.text };
                        draw_text(&mut cur, &lbl, box_x + pad_x, ry + 5.5, 8.8, bold, color);
                        draw_text_aligned(
                            &mut cur,
                            &val,
                            box_x + pad_x,
                            box_w - pad_x * 2.0,
                            ry + 5.5,
                            8.8,
                            bold,
                            color,
                            "right",
                        );
                    }
                    cur_y = ry;
                }
                y = box_y - 12.0;
            }
            "text_block" => {
                let title = value_as_str(bobj.get("title"));
                let size = bobj.get("size").and_then(Value::as_f64).unwrap_or(8.5);
                let bold = bobj.get("bold").and_then(Value::as_bool).unwrap_or(false);
                let muted = bobj.get("muted").and_then(Value::as_bool).unwrap_or(false);
                let align = bobj
                    .get("align")
                    .and_then(Value::as_str)
                    .unwrap_or("left")
                    .to_ascii_lowercase();
                let color = if muted { theme.muted } else { theme.text };
                let line_h = size * 1.38;

                let mut raw_lines: Vec<String> = Vec::new();
                if let Some(txt) = bobj.get("text").and_then(Value::as_str) {
                    raw_lines.push(txt.to_string());
                }
                if let Some(arr) = bobj.get("lines").and_then(Value::as_array) {
                    for l in arr {
                        raw_lines.push(value_as_str(Some(l)));
                    }
                }
                if !title.is_empty() {
                    if y - (line_h + 16.0) < min_y {
                        start_new_page(&mut pages, &mut cur, &mut y);
                    }
                    draw_text(&mut cur, &title, m_left, y - 9.0, 9.0, true, theme.primary);
                    y -= 14.0;
                }
                for rl in &raw_lines {
                    for wl in wrap_text(rl, content_w, size, bold) {
                        if y - line_h < min_y {
                            start_new_page(&mut pages, &mut cur, &mut y);
                        }
                        draw_text_aligned(&mut cur, &wl, m_left, content_w, y - size, size, bold, color, &align);
                        y -= line_h;
                    }
                }
                y -= 8.0;
            }
            "qr" => {
                let data = bobj
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if data.is_empty() {
                    return Err("bad_request: qr block requires non-empty `data`".to_string());
                }
                let size = bobj
                    .get("size")
                    .and_then(Value::as_f64)
                    .unwrap_or(72.0)
                    .clamp(24.0, content_w.min(400.0));
                let ecc = parse_qr_ecc(bobj.get("ecc").and_then(Value::as_str));
                let quiet_zone = bobj
                    .get("quiet_zone")
                    .or_else(|| bobj.get("quiet"))
                    .and_then(Value::as_u64)
                    .unwrap_or(4)
                    .clamp(2, 8) as u32;
                let align = bobj
                    .get("align")
                    .and_then(Value::as_str)
                    .unwrap_or("left")
                    .to_ascii_lowercase();
                let caption = value_as_str(bobj.get("caption"));
                let radius = block_radius(bobj);
                let has_border = bobj.get("border").and_then(Value::as_bool).unwrap_or(false);
                let bg_opt = bobj
                    .get("bg")
                    .and_then(Value::as_str)
                    .map(|s| Rgb::from_hex(s, theme.card_bg));
                let has_card = has_border || bg_opt.is_some();
                let pad = if has_card { 8.0 } else { 0.0 };

                let cap_font_size = 7.5;
                let cap_line_h = 10.0;
                let inner_w = if caption.is_empty() {
                    size
                } else {
                    size.max(96.0).min((content_w - pad * 2.0).max(size))
                };
                let cap_lines = if caption.is_empty() {
                    Vec::new()
                } else {
                    wrap_text(&caption, inner_w, cap_font_size, false)
                };
                let cap_h = if cap_lines.is_empty() {
                    0.0
                } else {
                    5.0 + (cap_lines.len() as f64) * cap_line_h
                };

                let box_w = (inner_w + pad * 2.0).min(content_w);
                let box_h = pad * 2.0 + size + cap_h;

                if y - box_h < min_y {
                    start_new_page(&mut pages, &mut cur, &mut y);
                }

                let box_x = match align.as_str() {
                    "center" => m_left + ((content_w - box_w) / 2.0).max(0.0),
                    "right" => m_left + (content_w - box_w).max(0.0),
                    _ => m_left,
                };
                let box_y = y - box_h;

                if has_card {
                    let stroke = if has_border {
                        Some((theme.border, 0.7))
                    } else {
                        None
                    };
                    draw_rounded_rect(
                        &mut cur,
                        box_x,
                        box_y,
                        box_w,
                        box_h,
                        radius,
                        bg_opt,
                        stroke,
                    );
                }

                let qr_x = box_x + pad + ((inner_w - size) / 2.0).max(0.0);
                let qr_y = y - pad - size;
                draw_qr_vector(&mut cur, data, qr_x, qr_y, size, ecc, quiet_zone)?;

                if !cap_lines.is_empty() {
                    let mut cy = qr_y - 5.0;
                    for line in &cap_lines {
                        draw_text_aligned(
                            &mut cur,
                            line,
                            box_x + pad,
                            inner_w,
                            cy - cap_font_size,
                            cap_font_size,
                            false,
                            theme.muted,
                            "center",
                        );
                        cy -= cap_line_h;
                    }
                }
                y = box_y - 12.0;
            }
            "qr_panel" => {
                let data = bobj
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if data.is_empty() {
                    return Err("bad_request: qr_panel block requires non-empty `data`".to_string());
                }
                let size = bobj
                    .get("size")
                    .and_then(Value::as_f64)
                    .unwrap_or(78.0)
                    .clamp(32.0, (content_w * 0.45).max(48.0));
                let ecc = parse_qr_ecc(bobj.get("ecc").and_then(Value::as_str));
                let quiet_zone = bobj
                    .get("quiet_zone")
                    .or_else(|| bobj.get("quiet"))
                    .and_then(Value::as_u64)
                    .unwrap_or(4)
                    .clamp(2, 8) as u32;
                let title = value_as_str(bobj.get("title"));
                let radius = bobj
                    .get("radius")
                    .or_else(|| bobj.get("r"))
                    .and_then(Value::as_f64)
                    .unwrap_or(6.0)
                    .max(0.0);
                let bg = bobj
                    .get("bg")
                    .and_then(Value::as_str)
                    .map(|s| Rgb::from_hex(s, theme.card_bg))
                    .unwrap_or(theme.card_bg);
                let has_border = bobj.get("border").and_then(Value::as_bool).unwrap_or(true);

                let pad = 10.0;
                let gap = 12.0;
                let title_h = if title.is_empty() { 0.0 } else { 15.0 };
                let qr_x = m_left + pad;
                let right_x = qr_x + size + gap;
                let right_w = (m_left + content_w - pad - right_x).max(60.0);

                struct PreparedQrItem {
                    label: String,
                    lines: Vec<String>,
                    mono: bool,
                    font_size: f64,
                    line_h: f64,
                }

                let mut prepared: Vec<PreparedQrItem> = Vec::new();
                if let Some(arr) = bobj.get("items").and_then(Value::as_array) {
                    for it in arr {
                        let Some(o) = it.as_object() else {
                            continue;
                        };
                        let label = value_as_str(o.get("label"));
                        let val = value_as_str(o.get("value"));
                        let mono = o.get("mono").and_then(Value::as_bool).unwrap_or(false);
                        let font_size = if mono { 6.8 } else { 7.5 };
                        let line_h = font_size * 1.32;
                        let lines = wrap_text_font(&val, right_w, font_size, false, mono);
                        prepared.push(PreparedQrItem {
                            label,
                            lines,
                            mono,
                            font_size,
                            line_h,
                        });
                    }
                }

                let mut right_h = 0.0;
                for (idx, item) in prepared.iter().enumerate() {
                    if !item.label.is_empty() {
                        right_h += 9.5;
                    }
                    right_h += (item.lines.len() as f64) * item.line_h;
                    if idx + 1 < prepared.len() {
                        right_h += 4.0;
                    }
                }

                let body_h = size.max(right_h);
                let card_h = pad * 2.0 + title_h + body_h;

                if y - card_h < min_y {
                    start_new_page(&mut pages, &mut cur, &mut y);
                }

                let card_y = y - card_h;
                let stroke = if has_border {
                    Some((theme.border, 0.7))
                } else {
                    None
                };
                draw_rounded_rect(
                    &mut cur,
                    m_left,
                    card_y,
                    content_w,
                    card_h,
                    radius,
                    Some(bg),
                    stroke,
                );

                let mut cy = y - pad;
                if !title.is_empty() {
                    draw_text(
                        &mut cur,
                        &title.to_uppercase(),
                        m_left + pad,
                        cy - 9.0,
                        8.5,
                        true,
                        theme.primary,
                    );
                    cy -= title_h;
                }

                let qr_y = cy - size;
                draw_qr_vector(&mut cur, data, qr_x, qr_y, size, ecc, quiet_zone)?;

                let mut iy = cy;
                for (idx, item) in prepared.iter().enumerate() {
                    if !item.label.is_empty() {
                        draw_text(&mut cur, &item.label, right_x, iy - 7.0, 7.0, true, theme.muted);
                        iy -= 9.5;
                    }
                    for line in &item.lines {
                        draw_text_styled(
                            &mut cur,
                            line,
                            right_x,
                            iy - item.font_size,
                            item.font_size,
                            false,
                            item.mono,
                            theme.text,
                        );
                        iy -= item.line_h;
                    }
                    if idx + 1 < prepared.len() {
                        iy -= 4.0;
                    }
                }

                y = card_y - 12.0;
            }
            _ => {}
        }
    }

    pages.push(cur);
    let total_pages = pages.len();

    // Draw repeated footer on every page now that total_pages is known
    let footer_obj = spec.get("footer").and_then(Value::as_object);
    let footer_left = footer_obj
        .and_then(|f| f.get("left").or_else(|| f.get("text")))
        .and_then(Value::as_str)
        .unwrap_or("");
    let footer_tpl = footer_obj
        .and_then(|f| f.get("right_template"))
        .and_then(Value::as_str)
        .unwrap_or("Página {page} de {pages}");
    let show_page_numbers = footer_obj
        .and_then(|f| f.get("show_page_numbers"))
        .and_then(Value::as_bool)
        .unwrap_or(true);

    for (idx, p) in pages.iter_mut().enumerate() {
        let fy = m_bottom + 8.0;
        draw_line(p, m_left, fy + 10.0, m_left + content_w, fy + 10.0, theme.border, 0.5);
        if !footer_left.is_empty() {
            draw_text(p, footer_left, m_left, fy, 7.5, false, theme.muted);
        }
        if show_page_numbers {
            let num_txt = footer_tpl
                .replace("{page}", &(idx + 1).to_string())
                .replace("{pages}", &total_pages.to_string());
            draw_text_aligned(
                p,
                &num_txt,
                m_left,
                content_w,
                fy,
                7.5,
                false,
                theme.muted,
                "right",
            );
        }
    }

    Ok(build_pdf_from_pages_with_images(&pages, pw, ph, logo_img.as_ref()))
}

fn count_pdf_pages(pdf: &[u8]) -> i32 {
    let text = String::from_utf8_lossy(pdf);
    let mut count = 0i32;
    let bytes = text.as_bytes();
    let needle = b"/Type /Page";
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let next = bytes.get(i + needle.len()).copied();
            if next != Some(b's') {
                count += 1;
            }
            i += needle.len();
        } else {
            i += 1;
        }
    }
    count
}

fn extract_pdf_text(pdf: &[u8]) -> String {
    let text = String::from_utf8_lossy(pdf);
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'(' {
            i += 1;
            let mut s = String::new();
            while i < bytes.len() && bytes[i] != b')' {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 1;
                    // Decode simple octal escape (\341) back to char for readability
                    if i + 2 < bytes.len()
                        && bytes[i].is_ascii_digit()
                        && bytes[i + 1].is_ascii_digit()
                        && bytes[i + 2].is_ascii_digit()
                    {
                        if let Ok(oct) = u8::from_str_radix(
                            &String::from_utf8_lossy(&bytes[i..i + 3]),
                            8,
                        ) {
                            s.push(oct as char);
                            i += 3;
                            continue;
                        }
                    }
                    s.push(bytes[i] as char);
                } else {
                    s.push(bytes[i] as char);
                }
                i += 1;
            }
            let rest = &text[i.min(text.len())..];
            if rest.starts_with(") Tj") {
                out.push(s);
            }
        }
        i += 1;
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_inspects_document_and_table_pdfs() {
        let doc = build_text_pdf(
            "Cotización PROMG",
            &["Cliente: ACME Español".into(), "Total: $1,250.00 MXN".into()],
            612.0,
            792.0,
        );
        assert!(doc.starts_with(b"%PDF-1.4"));
        assert_eq!(count_pdf_pages(&doc), 1);
        let extracted = extract_pdf_text(&doc);
        assert!(extracted.contains("Cotización PROMG"));
        assert!(extracted.contains("Total: $1,250.00 MXN"));

        let tbl = build_table_pdf(
            "Factura",
            &["SKU".into(), "Cant".into(), "Importe".into()],
            &[vec!["CAM-01".into(), "2".into(), "1200.00".into()]],
            Some("Gracias por su compra"),
        );
        assert!(tbl.starts_with(b"%PDF-1.4"));
        assert_eq!(count_pdf_pages(&tbl), 1);
    }

    #[test]
    fn renders_multipage_corporate_quote_document() {
        let mut rows = Vec::new();
        for i in 1..=60 {
            rows.push(json!([
                format!("SKU-{i:03}"),
                format!("Descripción extensa de partida #{i} con acentos y ñ"),
                "2",
                "$1,500.00",
                "$3,000.00"
            ]));
        }
        let spec = json!({
            "page_size": "A4",
            "margin": 36,
            "theme": {
                "primary": "#0F3D73",
                "accent": "#2563EB",
                "text": "#0F172A",
                "muted": "#64748B",
                "border": "#E2E8F0"
            },
            "header": {
                "left": {
                    "title": "PROMG Ingeniería S.A. de C.V.",
                    "subtitle": "Soluciones de Automatización",
                    "lines": ["RFC: PIN010101AAA", "CDMX, México"]
                },
                "right": {
                    "title": "COTIZACIÓN",
                    "subtitle": "Folio: Q-2026-0042",
                    "items": [
                        { "label": "Fecha", "value": "2026-12-28" },
                        { "label": "Moneda", "value": "MXN" },
                        { "label": "TC", "value": "1.00" }
                    ]
                }
            },
            "blocks": [
                {
                    "type": "kv_grid",
                    "title": "Datos del Cliente",
                    "columns": 2,
                    "items": [
                        { "label": "Cliente", "value": "Industrias del Norte S.A." },
                        { "label": "Condiciones", "value": "30 días crédito" },
                        { "label": "Método de pago", "value": "Transferencia SPEI" },
                        { "label": "Entrega", "value": "5 días hábiles" }
                    ]
                },
                {
                    "type": "table",
                    "title": "Partidas",
                    "columns": [
                        { "label": "SKU", "width_pct": 14, "align": "left" },
                        { "label": "Descripción", "width_pct": 44, "align": "left" },
                        { "label": "Cant", "width_pct": 10, "align": "center" },
                        { "label": "P. Unit", "width_pct": 16, "align": "right" },
                        { "label": "Importe", "width_pct": 16, "align": "right" }
                    ],
                    "rows": rows
                },
                {
                    "type": "totals",
                    "items": [
                        { "label": "Subtotal", "value": "$180,000.00" },
                        { "label": "Descuento (5%)", "value": "-$9,000.00", "muted": true },
                        { "label": "IVA (16%)", "value": "$27,360.00" },
                        { "label": "TOTAL MXN", "value": "$198,360.00", "highlight": true }
                    ]
                },
                {
                    "type": "text_block",
                    "title": "Términos y Condiciones",
                    "text": "Precios en MXN más IVA. Vigencia de 15 días naturales.",
                    "muted": true
                }
            ],
            "footer": {
                "left": "PROMG Ingeniería — Documento generado con AION",
                "right_template": "Página {page} de {pages}"
            }
        });
        let pdf = render_structured_document(spec.as_object().unwrap()).expect("render ok");
        assert!(pdf.starts_with(b"%PDF-1.4"));
        let pages = count_pdf_pages(&pdf);
        assert!(pages >= 2, "expected multipage PDF, got {pages}");
        let txt = extract_pdf_text(&pdf);
        assert!(txt.contains("COTIZACIÓN"));
        assert!(txt.contains("Página 1 de"));
        assert!(txt.contains(&format!("Página {pages} de {pages}")));
        assert!(txt.contains("$198,360.00"));
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                if crc & 1 != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    fn png_chunk(ctype: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + data.len());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(ctype);
        out.extend_from_slice(data);
        let mut crc_buf = Vec::with_capacity(4 + data.len());
        crc_buf.extend_from_slice(ctype);
        crc_buf.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_buf).to_be_bytes());
        out
    }

    fn make_test_png(w: u32, h: u32, color_type: u8, pixels: &[u8]) -> Vec<u8> {
        let mut out = PNG_SIG.to_vec();
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.push(8); // bit_depth
        ihdr.push(color_type);
        ihdr.push(0); // compression
        ihdr.push(0); // filter
        ihdr.push(0); // interlace
        out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
        let channels = match color_type {
            2 => 3usize,
            6 => 4usize,
            _ => panic!("unsupported test color_type"),
        };
        let row_bytes = w as usize * channels;
        let mut raw = Vec::with_capacity((1 + row_bytes) * h as usize);
        for y in 0..h as usize {
            raw.push(0); // None filter
            raw.extend_from_slice(&pixels[y * row_bytes..(y + 1) * row_bytes]);
        }
        let idat = compress_to_vec_zlib(&raw, 6);
        out.extend_from_slice(&png_chunk(b"IDAT", &idat));
        out.extend_from_slice(&png_chunk(b"IEND", &[]));
        out
    }

    fn encode_base64(data: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
        let mut i = 0;
        while i < data.len() {
            let b0 = data[i];
            let b1 = if i + 1 < data.len() { data[i + 1] } else { 0 };
            let b2 = if i + 2 < data.len() { data[i + 2] } else { 0 };
            out.push(TABLE[(b0 >> 2) as usize] as char);
            out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
            if i + 1 < data.len() {
                out.push(TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
            } else {
                out.push('=');
            }
            if i + 2 < data.len() {
                out.push(TABLE[(b2 & 0x3F) as usize] as char);
            } else {
                out.push('=');
            }
            i += 3;
        }
        out
    }

    #[test]
    fn renders_png_logo_opaque_alpha_smask_and_flattened_and_data_uri() {
        // 2x2 RGB opaque PNG via bytes
        let rgb_pixels = vec![
            255, 0, 0, 0, 255, 0,
            0, 0, 255, 15, 61, 115,
        ];
        let rgb_png = make_test_png(2, 2, 2, &rgb_pixels);
        let spec_rgb = json!({
            "page_size": "A4",
            "header": {
                "logo": { "w": 80, "h": 40, "bytes": rgb_png },
                "left": { "title": "ACME" }
            },
            "blocks": []
        });
        let pdf_rgb = render_structured_document(spec_rgb.as_object().unwrap()).expect("rgb png");
        let rgb_txt = String::from_utf8_lossy(&pdf_rgb);
        assert!(rgb_txt.contains("/Filter /FlateDecode"));
        assert!(!rgb_txt.contains("/SMask"));
        assert!(rgb_txt.contains("/Im1 Do"));
        assert_eq!(count_pdf_pages(&pdf_rgb), 1);

        // 2x2 RGBA PNG via data:image/png;base64,... with real alpha (/SMask)
        let rgba_pixels = vec![
            255, 0, 0, 255, 0, 255, 0, 128,
            0, 0, 255, 0, 15, 61, 115, 255,
        ];
        let rgba_png = make_test_png(2, 2, 6, &rgba_pixels);
        let b64 = encode_base64(&rgba_png);
        let data_uri = format!("data:image/png;base64,{b64}");
        let spec_rgba = json!({
            "page_size": "A4",
            "header": {
                "logo": { "w": 80, "h": 40, "data": data_uri },
                "left": { "title": "ACME Alpha" }
            },
            "blocks": []
        });
        let pdf_rgba = render_structured_document(spec_rgba.as_object().unwrap()).expect("rgba png data uri");
        let rgba_txt = String::from_utf8_lossy(&pdf_rgba);
        assert!(rgba_txt.contains("/Filter /FlateDecode"));
        assert!(rgba_txt.contains("/SMask 6 0 R"));
        assert!(rgba_txt.contains("/ColorSpace /DeviceGray"));
        assert_eq!(count_pdf_pages(&pdf_rgba), 1);

        // Same RGBA PNG with raw base64 (no data: prefix) and flatten: true (white background, no /SMask)
        let spec_flat = json!({
            "page_size": "A4",
            "header": {
                "logo": { "w": 80, "h": 40, "data": b64, "flatten": true },
                "left": { "title": "ACME Flat" }
            },
            "blocks": []
        });
        let pdf_flat = render_structured_document(spec_flat.as_object().unwrap()).expect("rgba flat");
        let flat_txt = String::from_utf8_lossy(&pdf_flat);
        assert!(flat_txt.contains("/Filter /FlateDecode"));
        assert!(!flat_txt.contains("/SMask"));
        assert_eq!(count_pdf_pages(&pdf_flat), 1);

        // Unresolved http(s) URL in WASM returns explicit bad_request error
        let spec_url = json!({
            "page_size": "A4",
            "header": {
                "logo": { "w": 80, "h": 40, "url": "https://example.com/logo.png" },
                "left": { "title": "ACME" }
            },
            "blocks": []
        });
        let err = render_structured_document(spec_url.as_object().unwrap()).unwrap_err();
        assert!(err.contains("bad_request"));
    }

    #[test]
    fn keeps_jpeg_logo_dctdecode_support() {
        // Minimal valid JPEG SOI + SOF0 (16x8, 3 comps RGB) + EOI header
        let jpeg = vec![
            0xFF, 0xD8,
            0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x08, 0x00, 0x10, 0x03,
            0x01, 0x11, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01,
            0xFF, 0xD9,
        ];
        let spec = json!({
            "page_size": "A4",
            "header": {
                "logo": { "w": 64, "h": 32, "bytes": jpeg },
                "left": { "title": "JPEG Co" }
            },
            "blocks": []
        });
        let pdf = render_structured_document(spec.as_object().unwrap()).expect("jpeg ok");
        let txt = String::from_utf8_lossy(&pdf);
        assert!(txt.contains("/Filter /DCTDecode"));
        assert!(txt.contains("/Width 16 /Height 8"));
        assert_eq!(count_pdf_pages(&pdf), 1);
    }

    #[test]
    fn renders_bezier_rounded_corners_for_kv_grid_table_and_totals() {
        let spec_sharp = json!({
            "page_size": "A4",
            "blocks": [
                {
                    "type": "kv_grid",
                    "title": "Cliente",
                    "items": [{ "label": "Nombre", "value": "ACME" }]
                },
                {
                    "type": "table",
                    "columns": [{ "label": "SKU" }, { "label": "Total", "align": "right" }],
                    "rows": [["A-1", "$100.00"], ["A-2", "$200.00"]]
                },
                {
                    "type": "totals",
                    "radius": 0,
                    "items": [
                        { "label": "Subtotal", "value": "$300.00" },
                        { "label": "TOTAL", "value": "$300.00", "highlight": true }
                    ]
                }
            ]
        });
        let sharp_pdf = render_structured_document(spec_sharp.as_object().unwrap()).expect("sharp ok");
        let sharp_txt = String::from_utf8_lossy(&sharp_pdf);
        assert!(!sharp_txt.contains(" c "), "sharp PDF should not emit Bézier curves");

        let spec_round = json!({
            "page_size": "A4",
            "blocks": [
                {
                    "type": "kv_grid",
                    "radius": 8,
                    "title": "Cliente",
                    "items": [{ "label": "Nombre", "value": "ACME" }]
                },
                {
                    "type": "table",
                    "r": 6,
                    "columns": [{ "label": "SKU" }, { "label": "Total", "align": "right" }],
                    "rows": [["A-1", "$100.00"], ["A-2", "$200.00"]]
                },
                {
                    "type": "totals",
                    "radius": 6,
                    "items": [
                        { "label": "Subtotal", "value": "$300.00" },
                        { "label": "TOTAL", "value": "$300.00", "highlight": true }
                    ]
                }
            ]
        });
        let round_pdf = render_structured_document(spec_round.as_object().unwrap()).expect("round ok");
        let round_txt = String::from_utf8_lossy(&round_pdf);
        // Expected Bézier curves:
        // kv_grid (4 corners) + table header (2 top) + last zebra row (2 bottom) + table frame (4) + totals highlight (4) = 16
        let bezier_count = round_txt.matches(" c ").count();
        assert_eq!(bezier_count, 16, "unexpected Bézier curve count: {bezier_count}");
        assert!(round_txt.contains(" b Q"), "expected rounded fill+stroke path");
        assert!(round_txt.contains(" s Q"), "expected rounded outer table frame stroke");
        assert_eq!(count_pdf_pages(&round_pdf), 1);
    }

    #[test]
    fn renders_theme_accent_soft_header_badges_and_totals_card() {
        // Derived accent_soft = 12% of #2563EB blended over #FFFFFF
        let derived = PdfTheme::from_value(Some(&json!({ "accent": "#2563EB" })));
        let expected_soft = Rgb::from_hex("#2563EB", Rgb { r: 0.0, g: 0.0, b: 0.0 }).mix_with_white(0.12);
        assert!((derived.accent_soft.r - expected_soft.r).abs() < 1e-6);
        assert!((derived.accent_soft.g - expected_soft.g).abs() < 1e-6);
        assert!((derived.accent_soft.b - expected_soft.b).abs() < 1e-6);

        // Explicit accent_soft override
        let overridden = PdfTheme::from_value(Some(&json!({ "accent": "#2563EB", "accent_soft": "#E0E7FF" })));
        assert!((overridden.accent_soft.r - (0xE0 as f64 / 255.0)).abs() < 1e-6);

        let spec = json!({
            "page_size": "A4",
            "theme": {
                "primary": "#0F172A",
                "accent": "#2563EB"
            },
            "header": {
                "left": { "title": "Empresa SA" },
                "right": {
                    "title": "COT-001",
                    "lines": [
                        "Fecha: 2026-12-28",
                        { "text": "Vendedor: Ana López", "badge": true },
                        { "text": "VIGENTE", "bg": "#DCFCE7", "color": "#15803D", "radius": 8 },
                        { "text": "Nota interna", "badge": false, "color": "#64748B" }
                    ]
                }
            },
            "blocks": [
                {
                    "type": "totals",
                    "items": [
                        { "label": "Subtotal", "value": "$1,000.00" },
                        { "label": "Descuento", "value": "-$100.00", "muted": true },
                        { "label": "IVA 16%", "value": "$144.00" },
                        { "label": "TOTAL", "value": "$1,044.00", "highlight": true }
                    ]
                }
            ]
        });
        let pdf = render_structured_document(spec.as_object().unwrap()).expect("styled pdf ok");
        let txt = String::from_utf8_lossy(&pdf);
        // 2 badges (4 Bézier corners each) + 1 totals rounded card (4 Bézier corners) = 12 curves
        assert_eq!(txt.matches(" c ").count(), 12, "expected 12 Bézier curves for 2 badges + totals card");
        let soft_cmd = derived.accent_soft.fill_cmd();
        let accent_cmd = derived.accent.fill_cmd();
        assert!(txt.contains(&soft_cmd), "expected derived accent_soft fill `{soft_cmd}`");
        assert!(txt.contains(&accent_cmd), "expected accent fill `{accent_cmd}` for badge and TOTAL text");
        assert!(txt.contains("0.863 0.988 0.906 rg"), "expected custom badge bg #DCFCE7");
        assert!(txt.contains("0.082 0.502 0.239 rg"), "expected custom badge color #15803D");
        assert!(txt.contains("0.70 w"), "expected divider line above highlight row in totals");
        let extracted = extract_pdf_text(&pdf);
        assert!(extracted.contains("Vendedor: Ana López"));
        assert!(extracted.contains("VIGENTE"));
        assert!(extracted.contains("Nota interna"));
        assert!(extracted.contains("TOTAL"));
        assert_eq!(count_pdf_pages(&pdf), 1);
    }

    #[test]
    fn renders_vector_qr_block_with_ecc_alignment_caption_and_long_utf8() {
        let sat_url = "https://verificacfdi.facturaelectronica.sat.gob.mx/default.aspx?id=550E8400-E29B-41D4-A716-446655440000&re=AAA010101AAA&rr=XAXX010101000&tt=0000012345.670000&fe=AbCd1234";
        let long_utf8 = format!(
            "{sat_url}&nota={}",
            "Facturación_Electrónica_CFDI_4.0_México_ñÑáéíóú_".repeat(8)
        );
        assert!(long_utf8.chars().count() > 500, "test payload must exceed 500 chars");

        for ecc in ["L", "M", "Q", "H"] {
            let spec = json!({
                "page_size": "A4",
                "blocks": [
                    {
                        "type": "qr",
                        "data": sat_url,
                        "size": 72.0,
                        "ecc": ecc,
                        "align": "left",
                        "caption": "Verificación SAT CFDI 4.0",
                        "radius": 6.0,
                        "border": true,
                        "bg": "#F8FAFC"
                    },
                    {
                        "type": "qr",
                        "data": long_utf8,
                        "size": 96.0,
                        "ecc": ecc,
                        "align": "center",
                        "quiet_zone": 3
                    },
                    {
                        "type": "qr",
                        "data": "https://aion.dev/verify/right",
                        "size": 64.0,
                        "align": "right"
                    }
                ]
            });
            let pdf = render_structured_document(spec.as_object().unwrap())
                .unwrap_or_else(|e| panic!("qr render failed for ecc={ecc}: {e}"));
            assert!(pdf.starts_with(b"%PDF-1.4"));
            assert_eq!(count_pdf_pages(&pdf), 1);
            let txt = String::from_utf8_lossy(&pdf);
            let rect_count = txt.matches(" re f\n").count();
            assert!(
                rect_count > 100,
                "expected >100 vector QR rectangles (`re f`) for ecc={ecc}, got {rect_count}"
            );
            assert!(txt.contains(" c "), "expected Bézier curves for rounded qr card");
            let extracted = extract_pdf_text(&pdf);
            assert!(extracted.contains("Verificación SAT CFDI 4.0"));
        }
    }

    #[test]
    fn renders_cfdi_qr_panel_with_long_spaceless_sat_seals_and_mono_font() {
        let sat_url = "https://verificacfdi.facturaelectronica.sat.gob.mx/default.aspx?id=550E8400-E29B-41D4-A716-446655440000&re=EKU9003173C9&rr=XAXX010101000&tt=0000001044.000000&fe=Z9x8Y7w6";
        let sello_cfdi = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA7v8k9mN2pQ4rS6tU8vW0xY2zA4bC6dE8fG0hI2jK4lM6nO8pQ0rS2tU4vW6xY8zA0bC2dE4fG6hI8jK0lM2nO4pQ6rS8tU0vW2xY4zA6bC8dE0fG2hI4jK6lM8nO0pQ2rS4tU6vW8xY0zA2bC4dE6fG8hI0jK2lM4nO6pQ8rS0tU2vW4xY6zA8bC0dE2fG4hI6jK8lM0nO2pQ4rS6tU8vW0xY2zA4bC6dE8fG0hI2jK4lM6nO8pQ0rS2tU4vW6xY8zA0bC2dE4fG6hI8jK0lM2nO4pQ6rS8tU0vW2xY4zA==";
        let sello_sat = "QWERTYUIOPASDFGHJKLZXCVBNM0123456789+/qwertyuiopasdfghjklzxcvbnm".repeat(6);
        let cadena_original = format!(
            "||1.1|550E8400-E29B-41D4-A716-446655440000|2026-12-29T17:12:43|SAT970701NN3|{sello_cfdi}|00001000000504465028||"
        );
        assert!(sello_cfdi.len() > 300 && !sello_cfdi.contains(' '));
        assert!(sello_sat.len() > 300 && !sello_sat.contains(' '));
        assert!(cadena_original.len() > 350 && !cadena_original.contains(' '));

        // Verify direct wrapping of >300-char spaceless string fits right column width
        let right_w = 400.0;
        let wrapped_mono = wrap_text_font(sello_cfdi, right_w, 6.8, false, true);
        assert!(
            wrapped_mono.len() >= 3,
            "expected >300-char seal to wrap into multiple lines, got {}",
            wrapped_mono.len()
        );
        for line in &wrapped_mono {
            assert!(
                measure_text_font(line, 6.8, false, true) <= right_w + 0.01,
                "wrapped mono line overflowed right_w: {}",
                line
            );
        }
        assert_eq!(wrapped_mono.concat(), sello_cfdi);

        let spec = json!({
            "page_size": "A4",
            "margin": 36,
            "blocks": [
                {
                    "type": "qr_panel",
                    "title": "Timbre Fiscal Digital (CFDI 4.0)",
                    "data": sat_url,
                    "size": 78.0,
                    "ecc": "M",
                    "radius": 6.0,
                    "bg": "#F8FAFC",
                    "items": [
                        { "label": "Folio Fiscal (UUID)", "value": "550E8400-E29B-41D4-A716-446655440000", "mono": true },
                        { "label": "Sello Digital del CFDI", "value": sello_cfdi, "mono": true },
                        { "label": "Sello del SAT", "value": sello_sat, "mono": true },
                        { "label": "Cadena Original del Complemento de Certificación Digital del SAT", "value": cadena_original, "mono": false }
                    ]
                }
            ]
        });

        let pdf = render_structured_document(spec.as_object().unwrap()).expect("qr_panel ok");
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert_eq!(count_pdf_pages(&pdf), 1);
        let raw = String::from_utf8_lossy(&pdf);
        assert!(raw.contains("/BaseFont /Courier"), "expected Courier font resource");
        assert!(raw.contains("/F3 6.8 Tf"), "expected /F3 mono font for SAT seals");
        assert!(raw.matches(" re f\n").count() > 50, "expected vector QR modules");
        let extracted = extract_pdf_text(&pdf);
        assert!(extracted.contains("TIMBRE FISCAL DIGITAL (CFDI 4.0)"));
        assert!(extracted.contains("Sello Digital del CFDI"));
        assert!(extracted.contains("Sello del SAT"));
        assert!(extracted.contains("550E8400-E29B-41D4-A716-446655440000"));
    }

    #[test]
    fn paginates_qr_and_qr_panel_cleanly_near_bottom_edge() {
        let sat_url = "https://verificacfdi.facturaelectronica.sat.gob.mx/default.aspx?id=550E8400-E29B-41D4-A716-446655440000&re=AAA010101AAA&rr=XAXX010101000&tt=100.00&fe=12345678";
        let sello = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".repeat(10);

        // Push cursor near bottom of A4 page (842pt height, 36pt margin -> ~744pt usable)
        let spec_panel = json!({
            "page_size": "A4",
            "margin": 36,
            "blocks": [
                { "type": "spacer", "height": 680.0 },
                {
                    "type": "qr_panel",
                    "title": "Datos Fiscales",
                    "data": sat_url,
                    "size": 78.0,
                    "items": [
                        { "label": "Sello Digital del CFDI", "value": sello, "mono": true }
                    ]
                }
            ],
            "footer": {
                "left": "CFDI 4.0",
                "right_template": "Página {page} de {pages}"
            }
        });
        let pdf_panel = render_structured_document(spec_panel.as_object().unwrap()).expect("paginated qr_panel");
        assert_eq!(count_pdf_pages(&pdf_panel), 2, "qr_panel near bottom edge must paginate to page 2");
        let extracted = extract_pdf_text(&pdf_panel);
        assert!(extracted.contains("Página 2 de 2"));
        assert!(extracted.contains("DATOS FISCALES"));

        // Same check for standalone qr block near bottom edge
        let spec_qr = json!({
            "page_size": "A4",
            "margin": 36,
            "blocks": [
                { "type": "spacer", "height": 700.0 },
                {
                    "type": "qr",
                    "data": sat_url,
                    "size": 80.0,
                    "caption": "Escanea para verificar",
                    "border": true,
                    "radius": 6.0
                }
            ]
        });
        let pdf_qr = render_structured_document(spec_qr.as_object().unwrap()).expect("paginated qr");
        assert_eq!(count_pdf_pages(&pdf_qr), 2, "qr block near bottom edge must paginate to page 2");
    }

    #[test]
    fn rejects_empty_data_in_qr_and_qr_panel() {
        for btype in ["qr", "qr_panel"] {
            for data_val in [json!(""), json!("   "), Value::Null] {
                let spec = json!({
                    "page_size": "A4",
                    "blocks": [
                        {
                            "type": btype,
                            "data": data_val
                        }
                    ]
                });
                let err = render_structured_document(spec.as_object().unwrap()).unwrap_err();
                assert!(
                    err.contains("bad_request"),
                    "expected bad_request for {btype} with data={data_val:?}, got {err}"
                );
            }
        }
    }
}
