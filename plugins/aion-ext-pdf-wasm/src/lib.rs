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

fn pdf_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            c if c.is_ascii() && !c.is_control() => out.push(c),
            'á' => out.push('a'),
            'é' => out.push('e'),
            'í' => out.push('i'),
            'ó' => out.push('o'),
            'ú' => out.push('u'),
            'Á' => out.push('A'),
            'É' => out.push('E'),
            'Í' => out.push('I'),
            'Ó' => out.push('O'),
            'Ú' => out.push('U'),
            'ñ' => out.push('n'),
            'Ñ' => out.push('N'),
            _ => out.push(' '),
        }
    }
    out
}

fn build_pdf_from_pages(page_streams: &[String], pw: f64, ph: f64) -> Vec<u8> {
    // Object layout:
    // 1: Catalog
    // 2: Pages
    // 3: Font Helvetica
    // 4: Font Helvetica-Bold
    // For each page i (0..n):
    //   page_obj_id = 5 + 2*i
    //   content_obj_id = 6 + 2*i
    let mut objects: Vec<String> = Vec::new();
    let n = page_streams.len().max(1);
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 5 + 2 * i)).collect();

    objects.push("<< /Type /Catalog /Pages 2 0 R >>".to_string());
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        n
    ));
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string());
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".to_string());

    for (i, stream) in page_streams.iter().enumerate() {
        let content_id = 6 + 2 * i;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.0} {ph:.0}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {content_id} 0 R >>"
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            stream.len(),
            stream
        ));
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets = Vec::with_capacity(objects.len() + 1);
    offsets.push(0usize);
    for (idx, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        let obj_num = idx + 1;
        out.extend_from_slice(format!("{obj_num} 0 obj\n{body}\nendobj\n").as_bytes());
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

fn build_text_pdf(title: &str, lines: &[String], pw: f64, ph: f64) -> Vec<u8> {
    let margin = 50.0;
    let line_h = 16.0;
    let mut pages = Vec::new();
    let mut cur = String::new();
    let mut y = ph - margin;

    cur.push_str(&format!(
        "BT /F2 16 Tf {margin:.1} {y:.1} Td ({}) Tj ET\n",
        pdf_escape(title)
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
            pdf_escape(line)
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
            pdf_escape(title)
        ));
        *y_pos -= 24.0;
        for (c, h) in headers.iter().enumerate() {
            let x = margin + (c as f64) * col_w;
            buf.push_str(&format!(
                "BT /F2 10 Tf {x:.1} {:.1} Td ({}) Tj ET\n",
                *y_pos,
                pdf_escape(h)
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
                pdf_escape(cell)
            ));
        }
        y -= row_h;
    }

    if let Some(ft) = footer {
        cur.push_str(&format!(
            "BT /F1 9 Tf {margin:.1} {:.1} Td ({}) Tj ET\n",
            margin - 12.0,
            pdf_escape(ft)
        ));
    }
    pages.push(cur);
    build_pdf_from_pages(&pages, pw, ph)
}

fn count_pdf_pages(pdf: &[u8]) -> i32 {
    let text = String::from_utf8_lossy(pdf);
    // Match "/Type /Page" not followed by 's' (to exclude "/Type /Pages")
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
                    s.push(bytes[i] as char);
                } else {
                    s.push(bytes[i] as char);
                }
                i += 1;
            }
            // Check if followed by " Tj"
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
            "Cotizacion PROMG",
            &["Cliente: ACME".into(), "Total: $1,250.00 MXN".into()],
            612.0,
            792.0,
        );
        assert!(doc.starts_with(b"%PDF-1.4"));
        assert_eq!(count_pdf_pages(&doc), 1);
        let extracted = extract_pdf_text(&doc);
        assert!(extracted.contains("Cotizacion PROMG"));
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
}
