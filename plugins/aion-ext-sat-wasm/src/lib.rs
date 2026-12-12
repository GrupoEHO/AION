use std::io::Read;
use std::slice;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use flate2::read::DeflateDecoder;
use pkcs8::DecodePrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::RsaPrivateKey;
use serde_json::{json, Map, Value};
use sha1::{Digest as Sha1Digest, Sha1};

const SAT_AUTH_URL: &str =
    "https://cfdidescargamasivasolicitud.clouda.sat.gob.mx/Autenticacion/Autenticacion.svc";
const SAT_SOLICITA_URL: &str =
    "https://cfdidescargamasivasolicitud.clouda.sat.gob.mx/SolicitaDescargaService.svc";
const SAT_VERIFICA_URL: &str =
    "https://cfdidescargamasivasolicitud.clouda.sat.gob.mx/VerificaSolicitudDescargaService.svc";
const SAT_DESCARGA_URL: &str =
    "https://cfdidescargamasiva.clouda.sat.gob.mx/DescargaMasivaTercerosService.svc";

#[link(wasm_import_module = "aion_host")]
extern "C" {
    fn http_request(req_ptr: i32, req_len: i32) -> i64;
    fn clock_now_ms() -> i64;
}

#[cfg(target_arch = "wasm32")]
fn wasm_getrandom(buf: &mut [u8]) -> Result<(), getrandom::Error> {
    let mut state = (unsafe { clock_now_ms() } as u64) ^ 0x9E37_79B9_7F4A_7C15;
    for chunk in buf.chunks_mut(8) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let bytes = state.to_le_bytes();
        for (dst, src) in chunk.iter_mut().zip(bytes.iter()) {
            *dst = *src;
        }
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
getrandom::register_custom_getrandom!(wasm_getrandom);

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

fn unpack_ptr_len(packed: i64) -> (usize, usize) {
    let bits = packed as u64;
    let ptr = (bits >> 32) as u32 as usize;
    let len = (bits & 0xFFFF_FFFF) as u32 as usize;
    (ptr, len)
}

fn host_http_soap(
    url: &str,
    soap_action: &str,
    xml_body: &str,
    auth_token: Option<&str>,
) -> Result<(u16, String), String> {
    let mut headers = Map::new();
    headers.insert(
        "Content-Type".to_string(),
        Value::String("text/xml; charset=utf-8".to_string()),
    );
    headers.insert(
        "SOAPAction".to_string(),
        Value::String(format!("\"{soap_action}\"")),
    );
    if let Some(tok) = auth_token {
        headers.insert(
            "Authorization".to_string(),
            Value::String(format!("WRAP access_token=\"{tok}\"")),
        );
    }
    let req_json = json!({
        "method": "POST",
        "url": url,
        "headers": headers,
        "body": xml_body,
    });
    let payload = serde_json::to_vec(&req_json).map_err(|e| format!("http_error: {e}"))?;
    let packed = unsafe { http_request(payload.as_ptr() as i32, payload.len() as i32) };
    if packed == 0 {
        return Err("http_error: host http_request failed".to_string());
    }
    let (ptr, len) = unpack_ptr_len(packed);
    let resp_bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len) };
    let resp: Value =
        serde_json::from_slice(resp_bytes).map_err(|e| format!("http_error: {e}"))?;
    if let Some(err) = resp.get("error").and_then(Value::as_str) {
        return Err(format!("http_error: {err}"));
    }
    let status = resp.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
    let body = resp
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Ok((status, body))
}

fn arg_str(args: &[Value], idx: usize) -> Result<String, String> {
    args.get(idx)
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .ok_or_else(|| format!("bad_request: missing string arg {idx}"))
}

fn opt_arg_str(args: &[Value], idx: usize) -> Option<String> {
    args.get(idx)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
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
            .ok_or_else(|| "bad_request: non-byte element".to_string())?;
        out.push(n);
    }
    Ok(out)
}

fn load_sat_private_key(key_der: &[u8], password: &str) -> Result<RsaPrivateKey, String> {
    if let Ok(k) = RsaPrivateKey::from_pkcs8_encrypted_der(key_der, password) {
        return Ok(k);
    }
    if let Ok(k) = RsaPrivateKey::from_pkcs8_der(key_der) {
        return Ok(k);
    }
    Err("invalid_key: could not decrypt PKCS#8 .key with provided password".to_string())
}

fn sha1_b64(data: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(data);
    B64.encode(hasher.finalize())
}

fn sign_rsa_sha1_b64(key: &RsaPrivateKey, data: &[u8]) -> String {
    let signing_key = SigningKey::<Sha1>::new(key.clone());
    let sig = signing_key.sign(data);
    B64.encode(sig.to_bytes())
}

fn format_iso8601_utc(epoch_secs: u64) -> String {
    let secs = epoch_secs % 60;
    let mins = (epoch_secs / 60) % 60;
    let hours = (epoch_secs / 3600) % 24;
    let z = (epoch_secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hours:02}:{mins:02}:{secs:02}Z")
}

fn build_xmldsig_for_element(
    key: &RsaPrivateKey,
    cer_der: &[u8],
    canonical_element: &str,
    reference_uri: &str,
) -> String {
    let digest = sha1_b64(canonical_element.as_bytes());
    let signed_info = format!(
        r#"<SignedInfo xmlns="http://www.w3.org/2000/09/xmldsig#"><CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"></CanonicalizationMethod><SignatureMethod Algorithm="http://www.w3.org/2000/09/xmldsig#rsa-sha1"></SignatureMethod><Reference URI="{reference_uri}"><Transforms><Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"></Transform></Transforms><DigestMethod Algorithm="http://www.w3.org/2000/09/xmldsig#sha1"></DigestMethod><DigestValue>{digest}</DigestValue></Reference></SignedInfo>"#
    );
    let sig_val = sign_rsa_sha1_b64(key, signed_info.as_bytes());
    let cert_b64 = B64.encode(cer_der);
    format!(
        r#"<Signature xmlns="http://www.w3.org/2000/09/xmldsig#">{signed_info}<SignatureValue>{sig_val}</SignatureValue><KeyInfo><X509Data><X509Certificate>{cert_b64}</X509Certificate></X509Data></KeyInfo></Signature>"#
    )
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
        "autenticar" => {
            let cer = arg_bytes(&args, 0)?;
            let key_der = arg_bytes(&args, 1)?;
            let password = arg_str(&args, 2)?;
            let endpoint = opt_arg_str(&args, 3).unwrap_or_else(|| SAT_AUTH_URL.to_string());
            let key = load_sat_private_key(&key_der, &password)?;

            let now_secs = (unsafe { clock_now_ms() } / 1000).max(0) as u64;
            let created = format_iso8601_utc(now_secs);
            let expires = format_iso8601_utc(now_secs + 300);
            let uuid_id = format!("uuid-{now_secs}");
            let cert_b64 = B64.encode(&cer);

            let canonical_ts = format!(
                r#"<u:Timestamp xmlns:u="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd" u:Id="_0"><u:Created>{created}</u:Created><u:Expires>{expires}</u:Expires></u:Timestamp>"#
            );
            let digest = sha1_b64(canonical_ts.as_bytes());
            let signed_info = format!(
                r##"<SignedInfo xmlns="http://www.w3.org/2000/09/xmldsig#"><CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"></CanonicalizationMethod><SignatureMethod Algorithm="http://www.w3.org/2000/09/xmldsig#rsa-sha1"></SignatureMethod><Reference URI="#_0"><Transforms><Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"></Transform></Transforms><DigestMethod Algorithm="http://www.w3.org/2000/09/xmldsig#sha1"></DigestMethod><DigestValue>{digest}</DigestValue></Reference></SignedInfo>"##
            );
            let sig_val = sign_rsa_sha1_b64(&key, signed_info.as_bytes());

            let envelope = format!(
                r##"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" xmlns:u="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-utility-1.0.xsd"><s:Header><o:Security s:mustUnderstand="1" xmlns:o="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-wssecurity-secext-1.0.xsd">{canonical_ts}<o:BinarySecurityToken u:Id="{uuid_id}" ValueType="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-x509-token-profile-1.0#X509v3" EncodingType="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-soap-message-security-1.0#Base64Binary">{cert_b64}</o:BinarySecurityToken><Signature xmlns="http://www.w3.org/2000/09/xmldsig#">{signed_info}<SignatureValue>{sig_val}</SignatureValue><KeyInfo><o:SecurityTokenReference><o:Reference ValueType="http://docs.oasis-open.org/wss/2004/01/oasis-200401-wss-x509-token-profile-1.0#X509v3" URI="#{uuid_id}"/></o:SecurityTokenReference></KeyInfo></Signature></o:Security></s:Header><s:Body><Autentica xmlns="http://DescargaMasivaTerceros.gob.mx"/></s:Body></s:Envelope>"##
            );

            let (status, body) = host_http_soap(
                &endpoint,
                "http://DescargaMasivaTerceros.gob.mx/IAutenticacion/Autentica",
                &envelope,
                None,
            )?;
            if status < 200 || status >= 300 {
                return Err(format!("http_error: SAT Autentica returned HTTP {status}"));
            }
            let token = xml_get_tag(&body, "AutenticaResult");
            if token.is_empty() {
                return Err("xml_error: missing AutenticaResult in SAT response".to_string());
            }
            Ok(Value::String(token))
        }
        "solicitar_descarga" => {
            let token = arg_str(&args, 0)?;
            let cer = arg_bytes(&args, 1)?;
            let key_der = arg_bytes(&args, 2)?;
            let password = arg_str(&args, 3)?;
            let rfc = arg_str(&args, 4)?;
            let fecha_inicio = arg_str(&args, 5)?;
            let fecha_fin = arg_str(&args, 6)?;
            let tipo = opt_arg_str(&args, 7).unwrap_or_else(|| "CFDI".to_string());
            let endpoint = opt_arg_str(&args, 8).unwrap_or_else(|| SAT_SOLICITA_URL.to_string());
            let key = load_sat_private_key(&key_der, &password)?;

            let solicitud_attrs = format!(
                r#"FechaFinal="{fecha_fin}" FechaInicial="{fecha_inicio}" RfcReceptor="{rfc}" RfcSolicitante="{rfc}" TipoSolicitud="{tipo}""#
            );
            let canonical_sol = format!(
                r#"<des:SolicitaDescargaRecibidos xmlns:des="http://DescargaMasivaTerceros.sat.gob.mx"><des:solicitud {solicitud_attrs}></des:solicitud></des:SolicitaDescargaRecibidos>"#
            );
            let sig = build_xmldsig_for_element(&key, &cer, &canonical_sol, "");
            let envelope = format!(
                r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" xmlns:des="http://DescargaMasivaTerceros.sat.gob.mx"><s:Header/><s:Body><des:SolicitaDescargaRecibidos><des:solicitud {solicitud_attrs}>{sig}</des:solicitud></des:SolicitaDescargaRecibidos></s:Body></s:Envelope>"#
            );

            let (status, body) = host_http_soap(
                &endpoint,
                "http://DescargaMasivaTerceros.sat.gob.mx/ISolicitaDescargaService/SolicitaDescargaRecibidos",
                &envelope,
                Some(&token),
            )?;
            if status < 200 || status >= 300 {
                return Err(format!("http_error: SAT SolicitaDescarga returned HTTP {status}"));
            }
            Ok(json!({
                "id_solicitud": xml_get_attr(&body, "SolicitaDescargaRecibidosResult", "IdSolicitud"),
                "cod_estatus": xml_get_attr(&body, "SolicitaDescargaRecibidosResult", "CodEstatus"),
                "mensaje": xml_get_attr(&body, "SolicitaDescargaRecibidosResult", "Mensaje"),
            }))
        }
        "verificar_solicitud" => {
            let token = arg_str(&args, 0)?;
            let cer = arg_bytes(&args, 1)?;
            let key_der = arg_bytes(&args, 2)?;
            let password = arg_str(&args, 3)?;
            let rfc = arg_str(&args, 4)?;
            let id_solicitud = arg_str(&args, 5)?;
            let endpoint = opt_arg_str(&args, 6).unwrap_or_else(|| SAT_VERIFICA_URL.to_string());
            let key = load_sat_private_key(&key_der, &password)?;

            let attrs = format!(r#"IdSolicitud="{id_solicitud}" RfcSolicitante="{rfc}""#);
            let canonical = format!(
                r#"<des:VerificaSolicitudDescarga xmlns:des="http://DescargaMasivaTerceros.sat.gob.mx"><des:solicitud {attrs}></des:solicitud></des:VerificaSolicitudDescarga>"#
            );
            let sig = build_xmldsig_for_element(&key, &cer, &canonical, "");
            let envelope = format!(
                r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" xmlns:des="http://DescargaMasivaTerceros.sat.gob.mx"><s:Header/><s:Body><des:VerificaSolicitudDescarga><des:solicitud {attrs}>{sig}</des:solicitud></des:VerificaSolicitudDescarga></s:Body></s:Envelope>"#
            );

            let (status, body) = host_http_soap(
                &endpoint,
                "http://DescargaMasivaTerceros.sat.gob.mx/IVerificaSolicitudDescargaService/VerificaSolicitudDescarga",
                &envelope,
                Some(&token),
            )?;
            if status < 200 || status >= 300 {
                return Err(format!("http_error: SAT VerificaSolicitud returned HTTP {status}"));
            }
            let ids_paquetes = xml_get_all_tags(&body, "IdsPaquetes");
            Ok(json!({
                "estado_solicitud": xml_get_attr(&body, "VerificaSolicitudDescargaResult", "EstadoSolicitud"),
                "cod_estatus": xml_get_attr(&body, "VerificaSolicitudDescargaResult", "CodEstatus"),
                "codigo_estado_solicitud": xml_get_attr(&body, "VerificaSolicitudDescargaResult", "CodigoEstadoSolicitud"),
                "numero_cfdis": xml_get_attr(&body, "VerificaSolicitudDescargaResult", "NumeroCFDIs"),
                "mensaje": xml_get_attr(&body, "VerificaSolicitudDescargaResult", "Mensaje"),
                "ids_paquetes": ids_paquetes,
            }))
        }
        "descargar_paquete" => {
            let token = arg_str(&args, 0)?;
            let cer = arg_bytes(&args, 1)?;
            let key_der = arg_bytes(&args, 2)?;
            let password = arg_str(&args, 3)?;
            let rfc = arg_str(&args, 4)?;
            let id_paquete = arg_str(&args, 5)?;
            let endpoint = opt_arg_str(&args, 6).unwrap_or_else(|| SAT_DESCARGA_URL.to_string());
            let key = load_sat_private_key(&key_der, &password)?;

            let attrs = format!(r#"IdPaquete="{id_paquete}" RfcSolicitante="{rfc}""#);
            let canonical = format!(
                r#"<des:PeticionDescargaMasivaTercerosEntrada xmlns:des="http://DescargaMasivaTerceros.sat.gob.mx"><des:peticionDescarga {attrs}></des:peticionDescarga></des:PeticionDescargaMasivaTercerosEntrada>"#
            );
            let sig = build_xmldsig_for_element(&key, &cer, &canonical, "");
            let envelope = format!(
                r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" xmlns:des="http://DescargaMasivaTerceros.sat.gob.mx"><s:Header/><s:Body><des:PeticionDescargaMasivaTercerosEntrada><des:peticionDescarga {attrs}>{sig}</des:peticionDescarga></des:PeticionDescargaMasivaTercerosEntrada></s:Body></s:Envelope>"#
            );

            let (status, body) = host_http_soap(
                &endpoint,
                "http://DescargaMasivaTerceros.sat.gob.mx/IDescargaMasivaTercerosService/Descargar",
                &envelope,
                Some(&token),
            )?;
            if status < 200 || status >= 300 {
                return Err(format!("http_error: SAT Descargar returned HTTP {status}"));
            }
            Ok(json!({
                "cod_estatus": xml_get_attr(&body, "respuesta", "CodEstatus"),
                "mensaje": xml_get_attr(&body, "respuesta", "Mensaje"),
                "paquete_base64": xml_get_tag(&body, "Paquete"),
            }))
        }
        "extraer_cfdis_zip" => {
            let b64 = arg_str(&args, 0)?;
            let zip_bytes = B64
                .decode(b64.trim())
                .map_err(|e| format!("zip_error: invalid base64: {e}"))?;
            let entries = extract_zip_xml_entries(&zip_bytes)?;
            let out: Vec<Value> = entries
                .into_iter()
                .map(|(filename, xml)| json!({ "filename": filename, "xml": xml }))
                .collect();
            Ok(Value::Array(out))
        }
        "parse_cfdi_summary" => {
            let xml = arg_str(&args, 0)?;
            Ok(parse_cfdi_summary(&xml))
        }
        "xml_get_tag" => {
            let xml = arg_str(&args, 0)?;
            let tag = arg_str(&args, 1)?;
            Ok(Value::String(xml_get_tag(&xml, &tag)))
        }
        "xml_get_attr" => {
            let xml = arg_str(&args, 0)?;
            let tag = arg_str(&args, 1)?;
            let attr = arg_str(&args, 2)?;
            Ok(Value::String(xml_get_attr(&xml, &tag, &attr)))
        }
        "validate_rfc" => {
            let rfc = arg_str(&args, 0)?;
            Ok(Value::Bool(is_valid_rfc(&rfc)))
        }
        other => Err(format!("bad_request: unknown fn `{other}`")),
    }
}

fn extract_zip_xml_entries(zip: &[u8]) -> Result<Vec<(String, String)>, String> {
    // Minimal PKZIP local-file-header parser supporting Stored (0) and Deflate (8).
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 30 <= zip.len() {
        if &zip[pos..pos + 4] != b"PK\x03\x04" {
            break;
        }
        let method = u16::from_le_bytes([zip[pos + 8], zip[pos + 9]]);
        let comp_size =
            u32::from_le_bytes([zip[pos + 18], zip[pos + 19], zip[pos + 20], zip[pos + 21]])
                as usize;
        let name_len = u16::from_le_bytes([zip[pos + 26], zip[pos + 27]]) as usize;
        let extra_len = u16::from_le_bytes([zip[pos + 28], zip[pos + 29]]) as usize;
        let name_start = pos + 30;
        let data_start = name_start + name_len + extra_len;
        let data_end = data_start + comp_size;
        if data_end > zip.len() {
            return Err("zip_error: truncated zip entry".to_string());
        }
        let filename = String::from_utf8_lossy(&zip[name_start..name_start + name_len]).into_owned();
        let raw = &zip[data_start..data_end];
        let content_bytes = match method {
            0 => raw.to_vec(),
            8 => {
                let mut dec = DeflateDecoder::new(raw);
                let mut buf = Vec::new();
                dec.read_to_end(&mut buf)
                    .map_err(|e| format!("zip_error: deflate failed: {e}"))?;
                buf
            }
            m => return Err(format!("zip_error: unsupported compression method {m}")),
        };
        if filename.to_ascii_lowercase().ends_with(".xml") {
            out.push((
                filename,
                String::from_utf8_lossy(&content_bytes).into_owned(),
            ));
        }
        pos = data_end;
    }
    Ok(out)
}

fn xml_get_tag(xml: &str, tag: &str) -> String {
    xml_get_all_tags(xml, tag).into_iter().next().unwrap_or_default()
}

fn xml_get_all_tags(xml: &str, tag: &str) -> Vec<String> {
    let mut results = Vec::new();
    let bytes = xml.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let start = i + 1;
            if let Some(gt_rel) = xml[start..].find('>') {
                let open_inner = &xml[start..start + gt_rel];
                if !open_inner.starts_with('/') && !open_inner.ends_with('/') {
                    let full_name = open_inner.split_whitespace().next().unwrap_or("");
                    let local = full_name.rsplit(':').next().unwrap_or(full_name);
                    if local.eq_ignore_ascii_case(tag) {
                        let content_start = start + gt_rel + 1;
                        let close_pat = format!("</{full_name}>");
                        if let Some(close_rel) = xml[content_start..].find(&close_pat) {
                            results.push(xml[content_start..content_start + close_rel].trim().to_string());
                            i = content_start + close_rel + close_pat.len();
                            continue;
                        }
                    }
                }
                i = start + gt_rel + 1;
                continue;
            }
        }
        i += 1;
    }
    results
}

fn xml_get_attr(xml: &str, tag: &str, attr: &str) -> String {
    let bytes = xml.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let start = i + 1;
            if let Some(gt_rel) = xml[start..].find('>') {
                let inner = &xml[start..start + gt_rel];
                if !inner.starts_with('/') {
                    let full_name = inner.split_whitespace().next().unwrap_or("");
                    let local = full_name.rsplit(':').next().unwrap_or(full_name);
                    if local.eq_ignore_ascii_case(tag) {
                        if let Some(v) = find_xml_attr_in_tag(inner, attr) {
                            return v;
                        }
                    }
                }
                i = start + gt_rel + 1;
                continue;
            }
        }
        i += 1;
    }
    String::new()
}

fn find_xml_attr_in_tag(tag_inner: &str, attr: &str) -> Option<String> {
    let needle = format!("{}=", attr.to_ascii_lowercase());
    let lower_inner = tag_inner.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower_inner[search_from..].find(&needle) {
        let idx = search_from + rel;
        let boundary_ok = idx == 0
            || tag_inner.as_bytes()[idx - 1].is_ascii_whitespace();
        if boundary_ok {
            let rest = &tag_inner[idx + needle.len()..];
            let quote = rest.chars().next()?;
            if quote == '"' || quote == '\'' {
                let after = &rest[1..];
                let end = after.find(quote)?;
                return Some(after[..end].to_string());
            }
        }
        search_from = idx + needle.len();
    }
    None
}

fn parse_cfdi_summary(xml: &str) -> Value {
    json!({
        "version": xml_get_attr(xml, "Comprobante", "Version"),
        "serie": xml_get_attr(xml, "Comprobante", "Serie"),
        "folio": xml_get_attr(xml, "Comprobante", "Folio"),
        "fecha": xml_get_attr(xml, "Comprobante", "Fecha"),
        "subtotal": xml_get_attr(xml, "Comprobante", "SubTotal"),
        "total": xml_get_attr(xml, "Comprobante", "Total"),
        "moneda": xml_get_attr(xml, "Comprobante", "Moneda"),
        "tipo_comprobante": xml_get_attr(xml, "Comprobante", "TipoDeComprobante"),
        "no_certificado": xml_get_attr(xml, "Comprobante", "NoCertificado"),
        "rfc_emisor": xml_get_attr(xml, "Emisor", "Rfc"),
        "nombre_emisor": xml_get_attr(xml, "Emisor", "Nombre"),
        "rfc_receptor": xml_get_attr(xml, "Receptor", "Rfc"),
        "nombre_receptor": xml_get_attr(xml, "Receptor", "Nombre"),
        "uuid": xml_get_attr(xml, "TimbreFiscalDigital", "UUID"),
        "fecha_timbrado": xml_get_attr(xml, "TimbreFiscalDigital", "FechaTimbrado"),
    })
}

fn is_valid_rfc(rfc: &str) -> bool {
    let s = rfc.trim();
    let chars: Vec<char> = s.chars().collect();
    let (prefix_len, len_ok) = match chars.len() {
        12 => (3, true),
        13 => (4, true),
        _ => (0, false),
    };
    if !len_ok {
        return false;
    }
    let prefix_ok = chars[..prefix_len]
        .iter()
        .all(|c| c.is_ascii_uppercase() || *c == '&' || *c == 'Ñ');
    let date_ok = chars[prefix_len..prefix_len + 6]
        .iter()
        .all(|c| c.is_ascii_digit());
    let homo_ok = chars[prefix_len + 6..]
        .iter()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    prefix_ok && date_ok && homo_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cfdi_40_and_validates_rfc() {
        let cfdi = r#"<cfdi:Comprobante Version="4.0" Serie="A" Folio="1024" Fecha="2026-12-01T10:00:00" SubTotal="1000.00" Total="1160.00" Moneda="MXN" TipoDeComprobante="I" NoCertificado="00001000000504465028">
            <cfdi:Emisor Rfc="AAA010101AAA" Nombre="PROVEEDOR SA DE CV"/>
            <cfdi:Receptor Rfc="XAXX010101000" Nombre="PUBLICO EN GENERAL"/>
            <cfdi:Complemento>
                <tfd:TimbreFiscalDigital UUID="12345678-1234-1234-1234-1234567890AB" FechaTimbrado="2026-12-01T10:00:05"/>
            </cfdi:Complemento>
        </cfdi:Comprobante>"#;

        let summary = parse_cfdi_summary(cfdi);
        assert_eq!(summary["version"], "4.0");
        assert_eq!(summary["total"], "1160.00");
        assert_eq!(summary["rfc_emisor"], "AAA010101AAA");
        assert_eq!(summary["uuid"], "12345678-1234-1234-1234-1234567890AB");
        assert!(is_valid_rfc("AAA010101AAA"));
        assert!(is_valid_rfc("XAXX010101000"));
        assert!(!is_valid_rfc("BAD"));
    }

    #[test]
    fn extracts_stored_xml_from_zip() {
        let filename = b"cfdi.xml";
        let data = b"<cfdi:Comprobante Version=\"4.0\"/>";
        let mut zip = Vec::new();
        zip.extend_from_slice(b"PK\x03\x04");
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(filename.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(filename);
        zip.extend_from_slice(data);

        let entries = extract_zip_xml_entries(&zip).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "cfdi.xml");
        assert_eq!(entries[0].1, "<cfdi:Comprobante Version=\"4.0\"/>");
    }
}
