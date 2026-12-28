use std::slice;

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

fn wrap_text(text: &str, max_width: f64, font_size: f64, bold: bool) -> Vec<String> {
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
            if measure_text(&candidate, font_size, bold) <= max_width {
                current = candidate;
            } else {
                if !current.is_empty() {
                    lines.push(current);
                }
                if measure_text(word, font_size, bold) <= max_width {
                    current = word.to_string();
                } else {
                    // Hard-break very long token
                    let mut chunk = String::new();
                    for ch in word.chars() {
                        let next = format!("{chunk}{ch}");
                        if !chunk.is_empty() && measure_text(&next, font_size, bold) > max_width {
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
}

#[derive(Clone, Debug)]
struct PdfTheme {
    primary: Rgb,
    secondary: Rgb,
    accent: Rgb,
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
struct EmbeddedJpeg {
    width: u32,
    height: u32,
    color_space: &'static str,
    bytes: Vec<u8>,
}

/// Minimal JPEG header parser to extract pixel dimensions & color space for PDF DCTDecode embedding.
fn parse_jpeg(data: &[u8]) -> Option<EmbeddedJpeg> {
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
            if w > 0 && h > 0 {
                return Some(EmbeddedJpeg {
                    width: w,
                    height: h,
                    color_space: cs,
                    bytes: data.to_vec(),
                });
            }
        }
        i += seg_len;
    }
    None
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
    let font = if bold { "/F2" } else { "/F1" };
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
    logo: Option<&EmbeddedJpeg>,
) -> Vec<u8> {
    // Object layout:
    // 1: Catalog
    // 2: Pages
    // 3: Font Helvetica (WinAnsiEncoding)
    // 4: Font Helvetica-Bold (WinAnsiEncoding)
    // Optional 5: Image XObject (/Im1) if logo present
    // Pages follow immediately after base objects.
    let n = page_streams.len().max(1);
    let img_obj_id = if logo.is_some() { Some(5usize) } else { None };
    let first_page_id = if logo.is_some() { 6usize } else { 5usize };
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

    if let Some(jpeg) = logo {
        let mut obj = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {} /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            jpeg.width,
            jpeg.height,
            jpeg.color_space,
            jpeg.bytes.len()
        )
        .into_bytes();
        obj.extend_from_slice(&jpeg.bytes);
        obj.extend_from_slice(b"\nendstream");
        objects.push(obj);
    }

    let xobj_res = if let Some(id) = img_obj_id {
        format!(" /XObject << /Im1 {id} 0 R >>")
    } else {
        String::new()
    };

    for (i, stream) in page_streams.iter().enumerate() {
        let content_id = first_page_id + 2 * i + 1;
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.0} {ph:.0}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >>{xobj_res} >> /Contents {content_id} 0 R >>"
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

    // Parse optional logo JPEG bytes
    let mut logo_jpeg: Option<EmbeddedJpeg> = None;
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
            let raw_arr = logo_obj
                .get("bytes")
                .or_else(|| logo_obj.get("data"))
                .and_then(Value::as_array);
            if let Some(arr) = raw_arr {
                let bytes = value_to_bytes(arr)?;
                if let Some(jpeg) = parse_jpeg(&bytes) {
                    logo_jpeg = Some(jpeg);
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
        if let Some(ref jpeg) = logo_jpeg {
            let scale = (logo_box_w / (jpeg.width as f64)).min(logo_box_h / (jpeg.height as f64));
            let dw = (jpeg.width as f64) * scale;
            let dh = (jpeg.height as f64) * scale;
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

                if y - card_h < min_y {
                    start_new_page(&mut pages, &mut cur, &mut y);
                }
                let card_y = y - card_h;
                draw_rect(
                    &mut cur,
                    m_left,
                    card_y,
                    content_w,
                    card_h,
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

                let draw_table_header = |buf: &mut String, y_pos: &mut f64| {
                    let hh = 22.0;
                    draw_rect(buf, m_left, *y_pos - hh, content_w, hh, Some(header_bg), None);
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
                draw_table_header(&mut cur, &mut y);

                let rows = bobj
                    .get("rows")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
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
                        start_new_page(&mut pages, &mut cur, &mut y);
                        draw_table_header(&mut cur, &mut y);
                    }

                    let row_y = y - row_h;
                    let fill = if zebra && r_idx % 2 == 1 {
                        Some(theme.row_alt_bg)
                    } else {
                        None
                    };
                    if fill.is_some() {
                        draw_rect(&mut cur, m_left, row_y, content_w, row_h, fill, None);
                    }
                    draw_line(&mut cur, m_left, row_y, m_left + content_w, row_y, theme.border, 0.5);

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
                let box_w = (content_w * 0.44).clamp(180.0, 260.0);
                let box_x = m_left + content_w - box_w;
                let row_h = 18.0;
                let est_h = (items.len() as f64) * row_h + 10.0;
                if y - est_h < min_y {
                    start_new_page(&mut pages, &mut cur, &mut y);
                }

                for it in &items {
                    let Some(io) = it.as_object() else {
                        continue;
                    };
                    let lbl = value_as_str(io.get("label"));
                    let val = value_as_str(io.get("value"));
                    let bold = io.get("bold").and_then(Value::as_bool).unwrap_or(false);
                    let highlight = io.get("highlight").and_then(Value::as_bool).unwrap_or(false);
                    let muted = io.get("muted").and_then(Value::as_bool).unwrap_or(false);

                    let ry = y - row_h;
                    if highlight {
                        draw_rect(&mut cur, box_x, ry, box_w, row_h + 2.0, Some(theme.primary), None);
                        draw_text(&mut cur, &lbl, box_x + 8.0, ry + 6.0, 9.5, true, theme.header_text);
                        draw_text_aligned(
                            &mut cur,
                            &val,
                            box_x + 8.0,
                            box_w - 16.0,
                            ry + 6.0,
                            9.5,
                            true,
                            theme.header_text,
                            "right",
                        );
                    } else {
                        let color = if muted { theme.muted } else { theme.text };
                        draw_text(&mut cur, &lbl, box_x + 8.0, ry + 5.0, 8.8, bold, color);
                        draw_text_aligned(
                            &mut cur,
                            &val,
                            box_x + 8.0,
                            box_w - 16.0,
                            ry + 5.0,
                            8.8,
                            bold,
                            color,
                            "right",
                        );
                        draw_line(&mut cur, box_x, ry, box_x + box_w, ry, theme.border, 0.4);
                    }
                    y = ry;
                }
                y -= 14.0;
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

    Ok(build_pdf_from_pages_with_images(&pages, pw, ph, logo_jpeg.as_ref()))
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
}
