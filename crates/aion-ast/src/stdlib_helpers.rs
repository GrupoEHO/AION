//! Pure, zero-dependency helpers for `aion/std` time, URL, Base64, CSV, and random functions.
//! Shared across `aion-runtime-net`, `aion-runtime-ui`, `aion-web-wasm`, and `aion-cli`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

/// Howard Hinnant's proleptic Gregorian days-from-civil (1970-01-01 = 0).
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Howard Hinnant's proleptic Gregorian civil-from-days (1970-01-01 = 0).
pub fn civil_from_days(z: i64) -> (i32, i32, i32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if m <= 2 { y + 1 } else { y };
    (yr as i32, m as i32, d as i32)
}

/// Parses ISO-8601 (`YYYY-MM-DD`, `YYYY-MM-DDTHH:MM:SS[Z]`, or numeric epoch ms) into UTC epoch ms.
pub fn date_parse_ms(s: &str) -> i64 {
    let t = s.trim();
    if t.is_empty() {
        return 0;
    }
    if let Ok(n) = t.parse::<i64>() {
        return n;
    }
    let (date_part, time_part) = t
        .split_once('T')
        .or_else(|| t.split_once(' '))
        .unwrap_or((t, ""));
    let mut dp = date_part.split('-');
    let (Some(ys), Some(ms), Some(ds)) = (dp.next(), dp.next(), dp.next()) else {
        return 0;
    };
    let (Ok(y), Ok(m), Ok(d)) = (ys.parse::<i64>(), ms.parse::<i64>(), ds.parse::<i64>()) else {
        return 0;
    };
    if !(1..=12).contains(&m) || !(1..=days_in_month(y, m)).contains(&d) {
        return 0;
    }
    let days = days_from_civil(y, m, d);
    let mut secs = days * 86_400;
    if !time_part.is_empty() {
        let clean = time_part.trim_end_matches('Z').split('.').next().unwrap_or("");
        let mut tp = clean.split(':');
        let h: i64 = tp.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let min: i64 = tp.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let sec: i64 = tp.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        secs += h * 3600 + min * 60 + sec;
    }
    secs * 1000
}

/// Strictly parses `value` according to `fmt` (e.g. `"YYYY-MM-DD"`, `"d/M/YYYY"`, `"DD/MM/YYYY"`,
/// `"DD/MM/YYYY HH:mm"`, etc.) and returns `Some(utc_epoch_ms)` if valid, or `None` if invalid.
pub fn parse_date_strict_ms(value: &str, fmt: &str) -> Option<i64> {
    let val = value.trim();
    let f = fmt.trim();
    if val.is_empty() || f.is_empty() {
        return None;
    }
    let vb = val.as_bytes();
    let fb = f.as_bytes();
    let mut vi = 0usize;
    let mut fi = 0usize;

    let mut year: Option<i64> = None;
    let mut month: Option<i64> = None;
    let mut day: Option<i64> = None;
    let mut hour: i64 = 0;
    let mut minute: i64 = 0;
    let mut second: i64 = 0;

    let read_digits = |bytes: &[u8], pos: &mut usize, min_len: usize, max_len: usize| -> Option<i64> {
        let start = *pos;
        let mut end = start;
        while end < bytes.len() && (end - start) < max_len && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end - start < min_len {
            return None;
        }
        let s = std::str::from_utf8(&bytes[start..end]).ok()?;
        *pos = end;
        s.parse::<i64>().ok()
    };

    while fi < fb.len() {
        let rest = &f[fi..];
        if rest.starts_with("YYYY") {
            year = Some(read_digits(vb, &mut vi, 4, 4)?);
            fi += 4;
        } else if rest.starts_with("MM") {
            month = Some(read_digits(vb, &mut vi, 2, 2)?);
            fi += 2;
        } else if rest.starts_with('M') {
            month = Some(read_digits(vb, &mut vi, 1, 2)?);
            fi += 1;
        } else if rest.starts_with("DD") || rest.starts_with("dd") {
            day = Some(read_digits(vb, &mut vi, 2, 2)?);
            fi += 2;
        } else if rest.starts_with('D') || rest.starts_with('d') {
            day = Some(read_digits(vb, &mut vi, 1, 2)?);
            fi += 1;
        } else if rest.starts_with("HH") {
            hour = read_digits(vb, &mut vi, 2, 2)?;
            fi += 2;
        } else if rest.starts_with('H') {
            hour = read_digits(vb, &mut vi, 1, 2)?;
            fi += 1;
        } else if rest.starts_with("mm") {
            minute = read_digits(vb, &mut vi, 2, 2)?;
            fi += 2;
        } else if rest.starts_with("ss") {
            second = read_digits(vb, &mut vi, 2, 2)?;
            fi += 2;
        } else {
            if vi >= vb.len() || vb[vi] != fb[fi] {
                return None;
            }
            vi += 1;
            fi += 1;
        }
    }

    if vi != vb.len() {
        return None;
    }

    let y = year?;
    let m = month?;
    let d = day?;
    if !(1..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || !(1..=days_in_month(y, m)).contains(&d)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }
    let days = days_from_civil(y, m, d);
    Some((days * 86_400 + hour * 3600 + minute * 60 + second) * 1000)
}

/// Parses `value` into UTC epoch ms using optional `fmt` (e.g. `"d/M/YYYY"`, `"DD/MM/YYYY"`,
/// `"YYYY-MM-DD"`). Returns `0` for empty or invalid inputs without panicking.
pub fn parse_date_ms(value: &str, fmt: Option<&str>) -> i64 {
    let t = value.trim();
    if t.is_empty() {
        return 0;
    }
    if let Some(f) = fmt.map(str::trim).filter(|f| !f.is_empty()) {
        return parse_date_strict_ms(t, f).unwrap_or(0);
    }
    date_parse_ms(t)
}

/// Formats a `(year, month, day)` triple using tokens `YYYY`, `MM`, `M`, `DD`, `dd`, `D`, `d`.
pub fn format_date_ymd(year: i32, month: i32, day: i32, fmt: &str) -> String {
    let f = if fmt.trim().is_empty() {
        "YYYY-MM-DD"
    } else {
        fmt.trim()
    };
    let mut out = String::with_capacity(f.len() + 4);
    let mut i = 0;
    while i < f.len() {
        let rest = &f[i..];
        if rest.starts_with("YYYY") {
            out.push_str(&format!("{year:04}"));
            i += 4;
        } else if rest.starts_with("MM") {
            out.push_str(&format!("{month:02}"));
            i += 2;
        } else if rest.starts_with('M') {
            out.push_str(&month.to_string());
            i += 1;
        } else if rest.starts_with("DD") || rest.starts_with("dd") {
            out.push_str(&format!("{day:02}"));
            i += 2;
        } else if rest.starts_with('D') || rest.starts_with('d') {
            out.push_str(&day.to_string());
            i += 1;
        } else {
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Breaks a UTC epoch ms timestamp into `(year, month, day, hour, minute, second, weekday)` where Sunday=0.
pub fn date_parts_utc(ts_ms: i64) -> (i32, i32, i32, i32, i32, i32, i32) {
    let total_secs = ts_ms.div_euclid(1000);
    let days = total_secs.div_euclid(86_400);
    let rem = total_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let hour = (rem / 3600) as i32;
    let minute = ((rem % 3600) / 60) as i32;
    let second = (rem % 60) as i32;
    let weekday = ((days + 4).rem_euclid(7)) as i32; // 1970-01-01 was Thursday (4)
    (y, m, d, hour, minute, second, weekday)
}

/// Adds `amount` of `unit` (`ms|seconds|minutes|hours|days|weeks|months|years`) to UTC epoch ms.
pub fn date_add_ms(ts_ms: i64, amount: i64, unit: &str) -> i64 {
    match unit.trim().to_ascii_lowercase().as_str() {
        "ms" | "millisecond" | "milliseconds" => ts_ms.saturating_add(amount),
        "s" | "sec" | "second" | "seconds" => ts_ms.saturating_add(amount.saturating_mul(1_000)),
        "m" | "min" | "minute" | "minutes" => ts_ms.saturating_add(amount.saturating_mul(60_000)),
        "h" | "hr" | "hour" | "hours" => ts_ms.saturating_add(amount.saturating_mul(3_600_000)),
        "d" | "day" | "days" => ts_ms.saturating_add(amount.saturating_mul(86_400_000)),
        "w" | "week" | "weeks" => ts_ms.saturating_add(amount.saturating_mul(604_800_000)),
        "mo" | "month" | "months" => {
            let (y, m, d, h, min, s, _) = date_parts_utc(ts_ms);
            let total_m = (y as i64) * 12 + (m as i64 - 1) + amount;
            let ny = total_m.div_euclid(12);
            let nm = total_m.rem_euclid(12) + 1;
            let max_d = days_in_month(ny, nm);
            let nd = (d as i64).min(max_d);
            let days = days_from_civil(ny, nm, nd);
            let ms_rem = ts_ms.rem_euclid(1000);
            (days * 86_400 + (h as i64) * 3600 + (min as i64) * 60 + (s as i64)) * 1000 + ms_rem
        }
        "y" | "yr" | "year" | "years" => date_add_ms(ts_ms, amount.saturating_mul(12), "months"),
        _ => ts_ms,
    }
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Difference `(ts1_ms - ts2_ms)` in the requested unit.
pub fn date_diff(ts1_ms: i64, ts2_ms: i64, unit: &str) -> f64 {
    let diff = (ts1_ms - ts2_ms) as f64;
    match unit.trim().to_ascii_lowercase().as_str() {
        "ms" | "millisecond" | "milliseconds" => diff,
        "s" | "sec" | "second" | "seconds" => diff / 1_000.0,
        "m" | "min" | "minute" | "minutes" => diff / 60_000.0,
        "h" | "hr" | "hour" | "hours" => diff / 3_600_000.0,
        "w" | "week" | "weeks" => diff / 604_800_000.0,
        _ => diff / 86_400_000.0, // days default
    }
}

/// RFC 3986 percent-encoding.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

/// RFC 3986 percent-decoding (also decodes `+` as space).
pub fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard RFC 4648 Base64 encoding for arbitrary bytes (with `=` padding).
pub fn base64_encode_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Standard RFC 4648 Base64 encoding for UTF-8 strings.
pub fn base64_encode(s: &str) -> String {
    base64_encode_bytes(s.as_bytes())
}

/// Standard RFC 4648 Base64 decoding to raw bytes.
///
/// Tolerates ASCII whitespace (` `, `\n`, `\r`, `\t`) and omitted `=` padding.
/// Returns an empty `Vec<u8>` on invalid Base64 input without panicking.
pub fn base64_decode_bytes(s: &str) -> Vec<u8> {
    let mut vals = Vec::with_capacity(s.len());
    let mut saw_pad = false;
    let mut pad_count = 0usize;
    for b in s.bytes() {
        match b {
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            b'=' => {
                saw_pad = true;
                pad_count += 1;
                if pad_count > 2 {
                    return Vec::new();
                }
                continue;
            }
            _ if saw_pad => return Vec::new(),
            b'A'..=b'Z' => vals.push(b - b'A'),
            b'a'..=b'z' => vals.push(b - b'a' + 26),
            b'0'..=b'9' => vals.push(b - b'0' + 52),
            b'+' | b'-' => vals.push(62),
            b'/' | b'_' => vals.push(63),
            _ => return Vec::new(),
        }
    }
    if vals.is_empty() || vals.len() % 4 == 1 {
        return Vec::new();
    }
    if saw_pad && (vals.len() + pad_count) % 4 != 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    for chunk in vals.chunks(4) {
        if chunk.len() < 2 {
            break;
        }
        out.push((chunk[0] << 2) | (chunk[1] >> 4));
        if chunk.len() > 2 {
            out.push((chunk[1] << 4) | (chunk[2] >> 2));
        }
        if chunk.len() > 3 {
            out.push((chunk[2] << 6) | chunk[3]);
        }
    }
    out
}

/// Standard RFC 4648 Base64 decoding to UTF-8 string.
pub fn base64_decode(s: &str) -> String {
    String::from_utf8_lossy(&base64_decode_bytes(s)).into_owned()
}

/// Parses CSV text (first row headers, RFC 4180 quoted fields) into `Vec<BTreeMap<String, String>>`.
pub fn csv_parse(text: &str) -> Vec<BTreeMap<String, String>> {
    let rows = parse_csv_rows(text);
    if rows.len() < 2 {
        return Vec::new();
    }
    let headers = &rows[0];
    let mut out = Vec::with_capacity(rows.len() - 1);
    for row in &rows[1..] {
        if row.len() == 1 && row[0].is_empty() {
            continue;
        }
        let mut map = BTreeMap::new();
        for (idx, h) in headers.iter().enumerate() {
            let val = row.get(idx).cloned().unwrap_or_default();
            map.insert(h.trim().to_string(), val);
        }
        out.push(map);
    }
    out
}

fn parse_csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut cur_row = Vec::new();
    let mut cur_field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur_field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur_field.push(c);
            }
        } else {
            match c {
                '"' => in_quotes = true,
                ',' => {
                    cur_row.push(std::mem::take(&mut cur_field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    cur_row.push(std::mem::take(&mut cur_field));
                    rows.push(std::mem::take(&mut cur_row));
                }
                '\n' => {
                    cur_row.push(std::mem::take(&mut cur_field));
                    rows.push(std::mem::take(&mut cur_row));
                }
                _ => cur_field.push(c),
            }
        }
    }
    if !cur_field.is_empty() || !cur_row.is_empty() {
        cur_row.push(cur_field);
        rows.push(cur_row);
    }
    rows
}

/// Formats rows of `BTreeMap<String, String>` into RFC 4180 CSV text.
pub fn csv_stringify(rows: &[BTreeMap<String, String>]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let mut headers: Vec<String> = Vec::new();
    for row in rows {
        for k in row.keys() {
            if !headers.contains(k) {
                headers.push(k.clone());
            }
        }
    }
    let escape = |s: &str| -> String {
        if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    };
    let mut lines = Vec::with_capacity(rows.len() + 1);
    lines.push(headers.iter().map(|h| escape(h)).collect::<Vec<_>>().join(","));
    for row in rows {
        let line = headers
            .iter()
            .map(|h| escape(row.get(h).map(String::as_str).unwrap_or("")))
            .collect::<Vec<_>>()
            .join(",");
        lines.push(line);
    }
    lines.join("\n")
}

static RNG_STATE: AtomicU64 = AtomicU64::new(0);

fn next_u64() -> u64 {
    let mut cur = RNG_STATE.load(Ordering::Relaxed);
    if cur == 0 {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        cur = seed ^ 0xA076_1D64_78BD_642F;
        if cur == 0 {
            cur = 0x517C_C1B7_2722_0A95;
        }
    }
    // xorshift64*
    let mut x = cur;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    RNG_STATE.store(x, Ordering::Relaxed);
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

/// Uniform f64 in `[0.0, 1.0)`.
pub fn rand_f64() -> f64 {
    let bits = next_u64() >> 11;
    (bits as f64) * (1.0 / ((1u64 << 53) as f64))
}

/// Uniform i32 in `[min, max]` inclusive.
pub fn rand_int(min: i32, max: i32) -> i32 {
    let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
    let span = (hi as i64 - lo as i64 + 1) as u64;
    if span == 0 {
        return lo;
    }
    lo + ((next_u64() % span) as i32)
}
