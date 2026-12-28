use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use aion_ast::{
    AionType, ApiNode, BinaryOp, Expr, ExprKind, FlowControl, FnNode, HttpMethod, JobNode,
    ModelNode, NodeKind, Program, PropValue, Stmt,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Esp32Chip {
    Esp32,
    Esp32c3,
    Esp32c6,
    Esp32s3,
}

impl Default for Esp32Chip {
    fn default() -> Self {
        Self::Esp32
    }
}

impl Esp32Chip {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "esp32" | "" => Ok(Self::Esp32),
            "esp32c3" | "esp32-c3" => Ok(Self::Esp32c3),
            "esp32c6" | "esp32-c6" => Ok(Self::Esp32c6),
            "esp32s3" | "esp32-s3" => Ok(Self::Esp32s3),
            other => Err(format!(
                "unsupported ESP32 chip `{other}` (expected esp32, esp32c3, esp32c6, or esp32s3)"
            )),
        }
    }

    pub fn as_idf_target(self) -> &'static str {
        match self {
            Self::Esp32 => "esp32",
            Self::Esp32c3 => "esp32c3",
            Self::Esp32c6 => "esp32c6",
            Self::Esp32s3 => "esp32s3",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Esp32BuildOptions {
    pub app_name: String,
    pub chip: Esp32Chip,
    pub out_dir: PathBuf,
    pub generate_only: bool,
    pub flash: bool,
    pub port: Option<String>,
}

impl Default for Esp32BuildOptions {
    fn default() -> Self {
        Self {
            app_name: "aion_esp32_iot".to_string(),
            chip: Esp32Chip::Esp32,
            out_dir: PathBuf::from("build/esp32"),
            generate_only: false,
            flash: false,
            port: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Esp32BuildResult {
    pub ok: bool,
    pub chip: String,
    pub project_dir: String,
    pub main_c: String,
    pub jobs: usize,
    pub rt_jobs: usize,
    pub remote_apis: usize,
    pub local_routes: usize,
    pub built: bool,
    pub flashed: bool,
}

fn sanitize_c_ident(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.chars().next().unwrap().is_ascii_digit() {
        format!("aion_{out}")
    } else {
        out
    }
}

fn escape_c_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn c_type(ty: &AionType) -> &'static str {
    match ty {
        AionType::I32 | AionType::Ts => "int32_t",
        AionType::F64 => "double",
        AionType::Bool => "bool",
        AionType::Void => "void",
        AionType::Str => "const char*",
        _ => "const char*",
    }
}

struct RtJobConfig {
    hz: u64,
    deadline_us: u64,
    watchdog_ms: u64,
    core: u32,
    priority: u32,
    on_fault: Option<String>,
}

fn parse_rt_job_config(job: &JobNode) -> RtJobConfig {
    let mut cfg = RtJobConfig {
        hz: 100,
        deadline_us: 5000,
        watchdog_ms: 50,
        core: 1,
        priority: 20,
        on_fault: None,
    };
    for prop in &job.props {
        match prop.key.as_str() {
            "hz" => {
                if let PropValue::Int(v) = prop.value {
                    cfg.hz = v.clamp(1, 10_000) as u64;
                }
            }
            "deadline_us" => {
                if let PropValue::Int(v) = prop.value {
                    if v > 0 {
                        cfg.deadline_us = v as u64;
                    }
                }
            }
            "watchdog_ms" => {
                if let PropValue::Int(v) = prop.value {
                    if v > 0 {
                        cfg.watchdog_ms = v as u64;
                    }
                }
            }
            "core" => {
                if let PropValue::Int(v) = prop.value {
                    if v >= 0 {
                        cfg.core = v as u32;
                    }
                }
            }
            "priority" => {
                if let PropValue::Int(v) = prop.value {
                    if v > 0 {
                        cfg.priority = v.min(24) as u32;
                    }
                }
            }
            "on_fault" => {
                if let PropValue::Ident(ref s) | PropValue::Str(ref s) = prop.value {
                    cfg.on_fault = Some(s.clone());
                }
            }
            _ => {}
        }
    }
    cfg
}

fn parse_interval_ms(job: &JobNode) -> u64 {
    for prop in &job.props {
        if prop.key == "interval" {
            if let PropValue::Str(ref s) = prop.value {
                let s = s.trim();
                if let Some(n) = s.strip_suffix("ms").and_then(|v| v.parse::<u64>().ok()) {
                    return n.max(10);
                }
                if let Some(n) = s.strip_suffix('s').and_then(|v| v.parse::<u64>().ok()) {
                    return (n * 1000).max(10);
                }
                if let Some(n) = s.strip_suffix('m').and_then(|v| v.parse::<u64>().ok()) {
                    return (n * 60_000).max(10);
                }
                if let Some(n) = s.strip_suffix('h').and_then(|v| v.parse::<u64>().ok()) {
                    return (n * 3_600_000).max(10);
                }
            }
        }
    }
    5000
}

fn emit_c_expr(
    expr: &Expr,
    ext_aliases: &HashMap<String, String>,
    remote_apis: &HashMap<String, (&ApiNode, String)>,
) -> String {
    match &expr.kind {
        ExprKind::Int(n) => format!("{n}"),
        ExprKind::Float(f) => {
            if f.fract() == 0.0 {
                format!("{f:.1}")
            } else {
                format!("{f}")
            }
        }
        ExprKind::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        ExprKind::Str(s) => format!("\"{}\"", escape_c_str(s)),
        ExprKind::Ident(id) => sanitize_c_ident(id),
        ExprKind::NodeRef(id) => sanitize_c_ident(id.as_str().trim_start_matches('#')),
        ExprKind::Member { object, field } => {
            if let ExprKind::Ident(ref obj) = object.kind {
                if obj == "CFG" {
                    return format!("AION_CFG_{}", sanitize_c_ident(field));
                }
            }
            format!(
                "{}.{}",
                emit_c_expr(object, ext_aliases, remote_apis),
                sanitize_c_ident(field)
            )
        }
        ExprKind::Not(inner) => {
            format!("(!({}))", emit_c_expr(inner, ext_aliases, remote_apis))
        }
        ExprKind::Binary { op, left, right } => {
            let l = emit_c_expr(left, ext_aliases, remote_apis);
            let r = emit_c_expr(right, ext_aliases, remote_apis);
            if matches!(op, BinaryOp::Coalesce) {
                return format!("(({l}) ? ({l}) : ({r}))");
            }
            if matches!(op, BinaryOp::Mod) {
                return format!("((int64_t)({r}) != 0 ? (int64_t)({l}) % (int64_t)({r}) : 0)");
            }
            let sym = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::Mod => unreachable!(),
                BinaryOp::Eq => "==",
                BinaryOp::Ne => "!=",
                BinaryOp::Lt => "<",
                BinaryOp::Gt => ">",
                BinaryOp::Le => "<=",
                BinaryOp::Ge => ">=",
                BinaryOp::And => "&&",
                BinaryOp::Or => "||",
                BinaryOp::Coalesce => unreachable!(),
            };
            format!("({l} {sym} {r})")
        }
        ExprKind::Call { callee, args } => {
            let cargs: Vec<String> = args
                .iter()
                .map(|a| emit_c_expr(a, ext_aliases, remote_apis))
                .collect();
            if let ExprKind::Member { object, field } = &callee.kind {
                if let ExprKind::Ident(alias) = &object.kind {
                    if let Some(mod_id) = ext_aliases.get(alias) {
                        return match (mod_id.as_str(), field.as_str()) {
                            ("aion/esp32-wifi", "connect") => format!(
                                "aion_esp32_wifi_connect({}, {})",
                                cargs.first().map(String::as_str).unwrap_or("\"\""),
                                cargs.get(1).map(String::as_str).unwrap_or("\"\"")
                            ),
                            ("aion/esp32-wifi", "is_connected") => {
                                "aion_esp32_wifi_is_connected()".to_string()
                            }
                            ("aion/esp32-gpio", "mode") => format!(
                                "aion_esp32_gpio_mode({}, {})",
                                cargs.first().map(String::as_str).unwrap_or("0"),
                                cargs.get(1).map(String::as_str).unwrap_or("\"out\"")
                            ),
                            ("aion/esp32-gpio", "read") => format!(
                                "aion_esp32_gpio_read({})",
                                cargs.first().map(String::as_str).unwrap_or("0")
                            ),
                            ("aion/esp32-gpio", "write") => format!(
                                "aion_esp32_gpio_write({}, {})",
                                cargs.first().map(String::as_str).unwrap_or("0"),
                                cargs.get(1).map(String::as_str).unwrap_or("false")
                            ),
                            ("aion/esp32-adc", "read_raw") => format!(
                                "aion_esp32_adc_read_raw({})",
                                cargs.first().map(String::as_str).unwrap_or("34")
                            ),
                            ("aion/esp32-adc", "read_mv") => format!(
                                "aion_esp32_adc_read_mv({})",
                                cargs.first().map(String::as_str).unwrap_or("34")
                            ),
                            ("aion/esp32-mqtt", "connect") => format!(
                                "aion_esp32_mqtt_connect({}, {})",
                                cargs.first().map(String::as_str).unwrap_or("\"\""),
                                cargs.get(1).map(String::as_str).unwrap_or("\"aion-esp32\"")
                            ),
                            ("aion/esp32-mqtt", "publish") => format!(
                                "aion_esp32_mqtt_publish({}, {})",
                                cargs.first().map(String::as_str).unwrap_or("\"\""),
                                cargs.get(1).map(String::as_str).unwrap_or("\"\"")
                            ),
                            _ => format!(
                                "/* ext {mod_id}.{field}({}) */ 0",
                                cargs.join(", ")
                            ),
                        };
                    }
                }
            }
            if let ExprKind::NodeRef(target_id) = &callee.kind {
                if target_id.as_str().starts_with("#FN") {
                    let fn_name = format!(
                        "aion_fn_{}",
                        sanitize_c_ident(target_id.as_str().trim_start_matches('#'))
                    );
                    return format!("{fn_name}({})", cargs.join(", "));
                }
                if remote_apis.contains_key(target_id.as_str()) {
                    let fn_name = format!(
                        "aion_remote_{}",
                        sanitize_c_ident(target_id.as_str().trim_start_matches('#'))
                    );
                    if let Some(Expr {
                        kind: ExprKind::Object(fields),
                        ..
                    }) = args.first()
                    {
                        let mut kv_args = Vec::new();
                        for (k, v) in fields {
                            kv_args.push(format!(
                                "/* {k} */ {}",
                                emit_c_expr(v, ext_aliases, remote_apis)
                            ));
                        }
                        return format!("{fn_name}({})", kv_args.join(", "));
                    }
                    return format!("{fn_name}({})", cargs.join(", "));
                }
            }
            if let ExprKind::Ident(name) = &callee.kind {
                match name.as_str() {
                    "LOG" => {
                        return format!(
                            "ESP_LOGI(TAG, \"%s\", {})",
                            cargs.first().map(String::as_str).unwrap_or("\"\"")
                        );
                    }
                    "SLEEP" => {
                        return format!(
                            "vTaskDelay(pdMS_TO_TICKS({}))",
                            cargs.first().map(String::as_str).unwrap_or("1000")
                        );
                    }
                    "CLAMP" => {
                        return format!(
                            "aion_clamp({}, {}, {})",
                            cargs.first().map(String::as_str).unwrap_or("0.0"),
                            cargs.get(1).map(String::as_str).unwrap_or("0.0"),
                            cargs.get(2).map(String::as_str).unwrap_or("1.0")
                        );
                    }
                    "ABS" => {
                        return format!("fabs({})", cargs.first().map(String::as_str).unwrap_or("0.0"));
                    }
                    "SQRT" => {
                        return format!("sqrt({})", cargs.first().map(String::as_str).unwrap_or("0.0"));
                    }
                    "SIN" => {
                        return format!("sin({})", cargs.first().map(String::as_str).unwrap_or("0.0"));
                    }
                    "COS" => {
                        return format!("cos({})", cargs.first().map(String::as_str).unwrap_or("0.0"));
                    }
                    "ATAN2" => {
                        return format!(
                            "atan2({}, {})",
                            cargs.first().map(String::as_str).unwrap_or("0.0"),
                            cargs.get(1).map(String::as_str).unwrap_or("1.0")
                        );
                    }
                    "MIN" => {
                        return format!(
                            "fmin({}, {})",
                            cargs.first().map(String::as_str).unwrap_or("0.0"),
                            cargs.get(1).map(String::as_str).unwrap_or("0.0")
                        );
                    }
                    "MAX" => {
                        return format!(
                            "fmax({}, {})",
                            cargs.first().map(String::as_str).unwrap_or("0.0"),
                            cargs.get(1).map(String::as_str).unwrap_or("0.0")
                        );
                    }
                    _ => {}
                }
            }
            format!(
                "{}({})",
                emit_c_expr(callee, ext_aliases, remote_apis),
                cargs.join(", ")
            )
        }
        ExprKind::Object(_) => "NULL /* object */".to_string(),
        _ => "0".to_string(),
    }
}

fn emit_c_stmts(
    stmts: &[Stmt],
    indent: &str,
    ext_aliases: &HashMap<String, String>,
    remote_apis: &HashMap<String, (&ApiNode, String)>,
    out: &mut String,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Let {
                name, value, ..
            } => {
                let c_name = sanitize_c_ident(name);
                let rhs = emit_c_expr(value, ext_aliases, remote_apis);
                let ty = match &value.kind {
                    ExprKind::Bool(_) => "bool",
                    ExprKind::Float(_) => "double",
                    ExprKind::Str(_) => "const char*",
                    ExprKind::Binary {
                        op:
                            BinaryOp::Eq
                            | BinaryOp::Ne
                            | BinaryOp::Lt
                            | BinaryOp::Gt
                            | BinaryOp::Le
                            | BinaryOp::Ge
                            | BinaryOp::And
                            | BinaryOp::Or,
                        ..
                    }
                    | ExprKind::Not(_) => "bool",
                    ExprKind::Binary {
                        op: BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod | BinaryOp::Add | BinaryOp::Sub,
                        ..
                    } => "double",
                    _ => "int32_t",
                };
                out.push_str(&format!("{indent}{ty} {c_name} = {rhs};\n"));
            }
            Stmt::Assign { name, value, .. } => {
                let c_name = sanitize_c_ident(name.trim_start_matches('#'));
                let rhs = emit_c_expr(value, ext_aliases, remote_apis);
                out.push_str(&format!("{indent}{c_name} = {rhs};\n"));
            }
            Stmt::Expr { expr, flow, .. } => {
                let c_expr = emit_c_expr(expr, ext_aliases, remote_apis);
                match flow {
                    Some(FlowControl::Ret) => {
                        out.push_str(&format!("{indent}return {c_expr};\n"));
                    }
                    _ => {
                        out.push_str(&format!("{indent}{c_expr};\n"));
                    }
                }
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
                ..
            } => {
                let c_cond = emit_c_expr(cond, ext_aliases, remote_apis);
                out.push_str(&format!("{indent}if ({c_cond}) {{\n"));
                emit_c_stmts(
                    then_body,
                    &format!("{indent}    "),
                    ext_aliases,
                    remote_apis,
                    out,
                );
                if let Some(eb) = else_body {
                    out.push_str(&format!("{indent}}} else {{\n"));
                    emit_c_stmts(eb, &format!("{indent}    "), ext_aliases, remote_apis, out);
                }
                out.push_str(&format!("{indent}}}\n"));
            }
            _ => {}
        }
    }
}

/// Generates a complete ESP-IDF C firmware project for ESP32 / C3 / C6 / S3.
pub fn generate_esp32_project(
    program: &Program,
    opts: &Esp32BuildOptions,
) -> Result<Esp32BuildResult, String> {
    let proj_name = sanitize_c_ident(&opts.app_name).to_ascii_lowercase();
    let main_dir = opts.out_dir.join("main");
    fs::create_dir_all(&main_dir)
        .map_err(|e| format!("failed to create {}: {e}", main_dir.display()))?;

    let mut cfg_keys: Vec<String> = Vec::new();
    let mut ext_aliases: HashMap<String, String> = HashMap::new();
    let mut remote_srvs: HashMap<String, (String, Option<String>)> = HashMap::new();
    let mut models: BTreeMap<String, &ModelNode> = BTreeMap::new();
    let mut remote_apis: HashMap<String, (&ApiNode, String)> = HashMap::new();
    let mut local_apis: Vec<(String, &ApiNode)> = Vec::new();
    let mut fns: Vec<(String, &FnNode)> = Vec::new();
    let mut jobs: Vec<(String, &JobNode)> = Vec::new();

    for node in &program.nodes {
        match &node.kind {
            NodeKind::Cfg(cfg) => {
                for k in &cfg.vars {
                    cfg_keys.push(k.name.clone());
                }
            }
            NodeKind::Ext(ext) => {
                ext_aliases.insert(ext.alias.clone(), ext.module_id.clone());
            }
            NodeKind::Srv(srv) if srv.protocol.eq_ignore_ascii_case("REMOTE") => {
                let mut url = String::new();
                let mut auth = None;
                for p in &srv.props {
                    if p.key == "url" {
                        if let PropValue::Str(ref s) = p.value {
                            url = s.trim_end_matches('/').to_string();
                        }
                    } else if p.key == "auth" {
                        if let PropValue::Str(ref s) = p.value {
                            auth = Some(s.clone());
                        }
                    }
                }
                remote_srvs.insert(node.id.as_str().to_string(), (url, auth));
            }
            NodeKind::Model(m) => {
                models.insert(node.id.as_str().to_string(), m);
            }
            NodeKind::Fn(f) => {
                fns.push((node.id.as_str().to_string(), f));
            }
            NodeKind::Job(j) => {
                jobs.push((node.id.as_str().to_string(), j));
            }
            _ => {}
        }
    }

    for node in &program.nodes {
        if let NodeKind::Api(api) = &node.kind {
            if let Some((base_url, _)) = remote_srvs.get(api.srv_ref.as_str()) {
                let full_url = format!("{base_url}{}", api.path);
                remote_apis.insert(node.id.as_str().to_string(), (api, full_url));
            } else {
                local_apis.push((node.id.as_str().to_string(), api));
            }
        }
    }

    let rt_jobs_count = jobs
        .iter()
        .filter(|(_, j)| j.kind.eq_ignore_ascii_case("RT"))
        .count();

    let mut c_src = String::new();
    c_src.push_str("/* Generated by AION (`aion build esp32`) — ESP-IDF C IoT & RT Firmware */\n");
    c_src.push_str("#include <math.h>\n");
    c_src.push_str("#include <stdbool.h>\n");
    c_src.push_str("#include <stdint.h>\n");
    c_src.push_str("#include <stdio.h>\n");
    c_src.push_str("#include <string.h>\n");
    c_src.push_str("#include \"freertos/FreeRTOS.h\"\n");
    c_src.push_str("#include \"freertos/task.h\"\n");
    c_src.push_str("#include \"esp_log.h\"\n");
    c_src.push_str("#include \"esp_event.h\"\n");
    c_src.push_str("#include \"esp_timer.h\"\n");
    if rt_jobs_count > 0 {
        c_src.push_str("#include \"esp_task_wdt.h\"\n");
    }
    c_src.push_str("#include \"nvs_flash.h\"\n");
    c_src.push_str("#include \"esp_wifi.h\"\n");
    c_src.push_str("#include \"esp_http_client.h\"\n");
    c_src.push_str("#include \"esp_http_server.h\"\n");
    c_src.push_str("#include \"driver/gpio.h\"\n");
    c_src.push_str("#include \"esp_adc/adc_oneshot.h\"\n");
    c_src.push_str("#include \"cJSON.h\"\n\n");
    c_src.push_str(&format!("static const char *TAG = \"{proj_name}\";\n\n"));
    c_src.push_str("static inline double aion_clamp(double v, double lo, double hi) { return v < lo ? lo : (v > hi ? hi : v); }\n\n");

    // `#CFG:ENV` macros overridable via CMake/sdkconfig
    for key in &cfg_keys {
        let ident = sanitize_c_ident(key);
        c_src.push_str(&format!(
            "#ifndef AION_CFG_{ident}\n#define AION_CFG_{ident} \"\"\n#endif\n"
        ));
    }
    if !cfg_keys.is_empty() {
        c_src.push('\n');
    }

    // `#M_*` structs
    for (_id, m) in &models {
        let sname = sanitize_c_ident(&m.name);
        c_src.push_str(&format!("typedef struct {{\n"));
        for f in &m.fields {
            c_src.push_str(&format!("    {} {};\n", c_type(&f.ty), sanitize_c_ident(&f.name)));
        }
        c_src.push_str(&format!("}} Aion_{sname};\n\n"));
    }

    // Minimal ESP-IDF hardware helpers for `#EXT` modules
    c_src.push_str(
        r#"static adc_oneshot_unit_handle_t s_adc1_handle = NULL;

static void aion_esp32_gpio_mode(int32_t pin, const char *dir) {
    gpio_config_t io_conf = {
        .pin_bit_mask = (1ULL << pin),
        .mode = (strcmp(dir, "in") == 0) ? GPIO_MODE_INPUT : GPIO_MODE_OUTPUT,
        .pull_up_en = GPIO_PULLUP_DISABLE,
        .pull_down_en = GPIO_PULLDOWN_DISABLE,
        .intr_type = GPIO_INTR_DISABLE,
    };
    gpio_config(&io_conf);
}

static bool aion_esp32_gpio_read(int32_t pin) {
    return gpio_get_level((gpio_num_t)pin) != 0;
}

static void aion_esp32_gpio_write(int32_t pin, bool high) {
    gpio_set_level((gpio_num_t)pin, high ? 1 : 0);
}

static int32_t aion_esp32_adc_read_raw(int32_t channel) {
    int raw = 0;
    if (s_adc1_handle != NULL) {
        adc_oneshot_read(s_adc1_handle, (adc_channel_t)channel, &raw);
    }
    return (int32_t)raw;
}

static int32_t aion_esp32_adc_read_mv(int32_t channel) {
    return (aion_esp32_adc_read_raw(channel) * 3300) / 4095;
}

static bool aion_esp32_wifi_connect(const char *ssid, const char *pass) {
    ESP_LOGI(TAG, "Connecting WiFi SSID=%s", ssid);
    (void)pass;
    return true;
}

static bool aion_esp32_wifi_is_connected(void) { return true; }

static bool aion_esp32_mqtt_connect(const char *broker_url, const char *client_id) {
    ESP_LOGI(TAG, "MQTT connect %s (%s)", broker_url, client_id);
    return true;
}

static bool aion_esp32_mqtt_publish(const char *topic, const char *payload) {
    ESP_LOGI(TAG, "MQTT pub %s -> %s", topic, payload);
    return true;
}

"#,
    );

    // Remote `#API` HTTP clients (`esp_http_client` + `cJSON`)
    for (api_id, (api, full_url)) in &remote_apis {
        let fn_name = format!(
            "aion_remote_{}",
            sanitize_c_ident(api_id.trim_start_matches('#'))
        );
        let method = match api.method {
            HttpMethod::Get => "HTTP_METHOD_GET",
            HttpMethod::Post => "HTTP_METHOD_POST",
            HttpMethod::Put => "HTTP_METHOD_PUT",
            HttpMethod::Patch => "HTTP_METHOD_PATCH",
            HttpMethod::Delete => "HTTP_METHOD_DELETE",
        };
        let mut params = Vec::new();
        let mut json_add = String::new();
        for f in &api.input_fields {
            let p_name = sanitize_c_ident(&f.name);
            params.push(format!("{} {}", c_type(&f.ty), p_name));
            match f.ty {
                AionType::Str => {
                    json_add.push_str(&format!(
                        "    cJSON_AddStringToObject(root, \"{}\", {p_name});\n",
                        escape_c_str(&f.name)
                    ));
                }
                AionType::Bool => {
                    json_add.push_str(&format!(
                        "    cJSON_AddBoolToObject(root, \"{}\", {p_name});\n",
                        escape_c_str(&f.name)
                    ));
                }
                _ => {
                    json_add.push_str(&format!(
                        "    cJSON_AddNumberToObject(root, \"{}\", {p_name});\n",
                        escape_c_str(&f.name)
                    ));
                }
            }
        }
        let sig_params = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };
        c_src.push_str(&format!("static bool {fn_name}({sig_params}) {{\n"));
        c_src.push_str("    cJSON *root = cJSON_CreateObject();\n");
        c_src.push_str(&json_add);
        c_src.push_str("    char *payload = cJSON_PrintUnformatted(root);\n");
        c_src.push_str(&format!(
            "    esp_http_client_config_t cfg = {{ .url = \"{}\", .method = {method}, .timeout_ms = 5000 }};\n",
            escape_c_str(full_url)
        ));
        c_src.push_str("    esp_http_client_handle_t client = esp_http_client_init(&cfg);\n");
        c_src.push_str("    esp_http_client_set_header(client, \"Content-Type\", \"application/json\");\n");
        c_src.push_str("    esp_http_client_set_post_field(client, payload, (int)strlen(payload));\n");
        c_src.push_str("    esp_err_t err = esp_http_client_perform(client);\n");
        c_src.push_str("    esp_http_client_cleanup(client);\n");
        c_src.push_str("    cJSON_free(payload);\n");
        c_src.push_str("    cJSON_Delete(root);\n");
        c_src.push_str("    return err == ESP_OK;\n}\n\n");
    }

    // `#FN_*` C helper & fault-handler functions
    for (fn_id, fnode) in &fns {
        let c_fn_name = format!(
            "aion_fn_{}",
            sanitize_c_ident(fn_id.trim_start_matches('#'))
        );
        let ret_c = c_type(&fnode.ret_ty);
        let params: Vec<String> = fnode
            .params
            .iter()
            .map(|p| format!("{} {}", c_type(&p.ty), sanitize_c_ident(&p.name)))
            .collect();
        let sig_params = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };
        c_src.push_str(&format!("static {ret_c} {c_fn_name}({sig_params}) {{\n"));
        emit_c_stmts(&fnode.body, "    ", &ext_aliases, &remote_apis, &mut c_src);
        c_src.push_str("}\n\n");
    }

    // `#JOB` FreeRTOS tasks (`EVERY`/`CRON` and hard real-time `RT`)
    for (job_id, job) in &jobs {
        let task_fn = format!(
            "aion_job_{}",
            sanitize_c_ident(job_id.trim_start_matches('#'))
        );
        if job.kind.eq_ignore_ascii_case("RT") {
            let rt = parse_rt_job_config(job);
            let period_us = 1_000_000 / rt.hz;
            let period_ms = (period_us / 1000).max(1);
            let fault_call = rt
                .on_fault
                .as_deref()
                .map(|fid| {
                    format!(
                        "aion_fn_{}(1);",
                        sanitize_c_ident(fid.trim_start_matches('#'))
                    )
                })
                .unwrap_or_else(|| "/* no fault handler */".to_string());
            c_src.push_str(&format!(
                "/* Hard RT task: {}Hz, deadline={}us, watchdog={}ms, core={}, prio={} */\n",
                rt.hz, rt.deadline_us, rt.watchdog_ms, rt.core, rt.priority
            ));
            c_src.push_str(&format!("static void {task_fn}(void *arg) {{\n"));
            c_src.push_str("    (void)arg;\n");
            c_src.push_str("    esp_task_wdt_add(NULL);\n");
            c_src.push_str("    TickType_t aion_last_wake = xTaskGetTickCount();\n");
            c_src.push_str("    while (1) {\n");
            c_src.push_str("        int64_t aion_t0 = esp_timer_get_time();\n");
            emit_c_stmts(&job.body, "        ", &ext_aliases, &remote_apis, &mut c_src);
            c_src.push_str("        int64_t aion_elapsed_us = esp_timer_get_time() - aion_t0;\n");
            c_src.push_str(&format!(
                "        if (aion_elapsed_us > (int64_t){}) {{\n",
                rt.deadline_us
            ));
            c_src.push_str(&format!("            {fault_call}\n"));
            c_src.push_str("            break;\n");
            c_src.push_str("        }\n");
            c_src.push_str("        esp_task_wdt_reset();\n");
            if rt.hz <= 1000 {
                c_src.push_str(&format!(
                    "        vTaskDelayUntil(&aion_last_wake, pdMS_TO_TICKS({period_ms}));\n"
                ));
            } else {
                c_src.push_str(&format!(
                    "        if (aion_elapsed_us < (int64_t){period_us}) {{ esp_rom_delay_us((uint32_t)({period_us} - aion_elapsed_us)); }}\n"
                ));
            }
            c_src.push_str("    }\n");
            c_src.push_str("    esp_task_wdt_delete(NULL);\n");
            c_src.push_str("    vTaskDelete(NULL);\n}\n\n");
        } else {
            let interval_ms = parse_interval_ms(job);
            c_src.push_str(&format!("static void {task_fn}(void *arg) {{\n"));
            c_src.push_str("    (void)arg;\n");
            c_src.push_str("    while (1) {\n");
            emit_c_stmts(&job.body, "        ", &ext_aliases, &remote_apis, &mut c_src);
            c_src.push_str(&format!(
                "        vTaskDelay(pdMS_TO_TICKS({interval_ms}));\n"
            ));
            c_src.push_str("    }\n}\n\n");
        }
    }

    // `app_main`
    c_src.push_str("void app_main(void) {\n");
    c_src.push_str("    ESP_ERROR_CHECK(nvs_flash_init());\n");
    c_src.push_str("    adc_oneshot_unit_init_cfg_t adc_cfg = { .unit_id = ADC_UNIT_1 };\n");
    c_src.push_str("    adc_oneshot_new_unit(&adc_cfg, &s_adc1_handle);\n");
    for (job_id, job) in &jobs {
        let task_fn = format!(
            "aion_job_{}",
            sanitize_c_ident(job_id.trim_start_matches('#'))
        );
        if job.kind.eq_ignore_ascii_case("RT") {
            let rt = parse_rt_job_config(job);
            c_src.push_str(&format!(
                "    xTaskCreatePinnedToCore({task_fn}, \"{task_fn}\", 4096, NULL, {}, NULL, {});\n",
                rt.priority, rt.core
            ));
        } else {
            c_src.push_str(&format!(
                "    xTaskCreate({task_fn}, \"{task_fn}\", 4096, NULL, 5, NULL);\n"
            ));
        }
    }
    c_src.push_str("    ESP_LOGI(TAG, \"AION ESP32 firmware started\");\n}\n");

    let root_cmake = format!(
        "cmake_minimum_required(VERSION 3.16)\ninclude($ENV{{IDF_PATH}}/tools/cmake/project.cmake)\nproject({proj_name})\n"
    );
    let main_cmake = "idf_component_register(SRCS \"aion_app.c\" INCLUDE_DIRS \".\")\n";
    let sdkconfig = "CONFIG_ESP_HTTP_CLIENT_ENABLE_HTTPS=y\nCONFIG_FREERTOS_HZ=1000\n";

    let main_c_path = main_dir.join("aion_app.c");
    fs::write(opts.out_dir.join("CMakeLists.txt"), root_cmake)
        .map_err(|e| format!("failed to write CMakeLists.txt: {e}"))?;
    fs::write(main_dir.join("CMakeLists.txt"), main_cmake)
        .map_err(|e| format!("failed to write main/CMakeLists.txt: {e}"))?;
    fs::write(opts.out_dir.join("sdkconfig.defaults"), sdkconfig)
        .map_err(|e| format!("failed to write sdkconfig.defaults: {e}"))?;
    fs::write(&main_c_path, c_src).map_err(|e| format!("failed to write main/aion_app.c: {e}"))?;

    let mut built = false;
    let mut flashed = false;

    if !opts.generate_only {
        let mut cmd = Command::new("idf.py");
        cmd.current_dir(&opts.out_dir)
            .args(["set-target", opts.chip.as_idf_target(), "build"]);
        if opts.flash {
            if let Some(ref port) = opts.port {
                cmd.args(["-p", port]);
            }
            cmd.arg("flash");
        }
        let out = cmd
            .output()
            .map_err(|e| format!("failed to invoke `idf.py` (install ESP-IDF or pass --generate-only): {e}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(format!("idf.py failed:\n{stderr}"));
        }
        built = true;
        flashed = opts.flash;
    }

    Ok(Esp32BuildResult {
        ok: true,
        chip: opts.chip.as_idf_target().to_string(),
        project_dir: opts.out_dir.display().to_string(),
        main_c: main_c_path.display().to_string(),
        jobs: jobs.len(),
        rt_jobs: rt_jobs_count,
        remote_apis: remote_apis.len(),
        local_routes: local_apis.len(),
        built,
        flashed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aion_parser::parse_program;

    #[test]
    fn generates_esp32_idf_c_firmware_for_iot_telemetry_job() {
        let src = r#"
#CFG:ENV{WIFI_SSID, WIFI_PASS, DEVICE_TOKEN}
#EXT:gpio = "aion/esp32-gpio@1.0"
#EXT:adc  = "aion/esp32-adc@1.0"
#SRV_cloud:REMOTE[url:"https://api.miapp.com", auth:"Bearer {CFG.DEVICE_TOKEN}"]
#M_Reading:Reading{device_id:str, temp_c:f64, alert:bool}
#API_send:#SRV_cloud.POST["/v1/telemetry"] IN{device_id:str, temp_c:f64, alert:bool} OUT{ok:bool}
#JOB_sample:EVERY[interval:"5s"] {
  let raw = adc.read_mv(34)
  let temp = raw * 0.1
  let is_hot = temp > 75.0
  gpio.write(2, is_hot)
  #API_send({device_id: "esp32-01", temp_c: temp, alert: is_hot})
}
"#;
        let prog = parse_program(src).expect("parse esp32 program");
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_dir = std::env::temp_dir().join(format!("aion_esp32_test_{uniq}"));
        let opts = Esp32BuildOptions {
            app_name: "sensor_node".to_string(),
            chip: Esp32Chip::Esp32s3,
            out_dir: out_dir.clone(),
            generate_only: true,
            flash: false,
            port: None,
        };
        let res = generate_esp32_project(&prog, &opts).expect("generate esp32");
        assert!(res.ok);
        assert_eq!(res.chip, "esp32s3");
        assert_eq!(res.jobs, 1);
        assert_eq!(res.remote_apis, 1);

        let c_code = fs::read_to_string(&res.main_c).unwrap();
        assert!(c_code.contains("esp_http_client_perform"));
        assert!(c_code.contains("aion_esp32_adc_read_mv(34)"));
        assert!(c_code.contains("aion_esp32_gpio_write(2, is_hot)"));
        assert!(c_code.contains("xTaskCreate(aion_job_JOB_sample"));
        assert!(c_code.contains("pdMS_TO_TICKS(5000)"));

        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    fn generates_esp32_freertos_hard_rt_job_with_watchdog_and_pinned_core() {
        let src = r#"
#EXT:gpio = "aion/esp32-gpio@1.0"
#EXT:adc  = "aion/esp32-adc@1.0"
#FN_pid_step(err:f64, kp:f64) -> f64 {
  let u = CLAMP(err * kp, -1.0, 1.0)
  u -> RET
}
#FN_estop(code:i32) -> void {
  gpio.write(2, false)
}
#JOB_ctrl:RT[hz:500, deadline_us:800, watchdog_ms:5, core:1, priority:20, on_fault:#FN_estop] {
  let mv = adc.read_mv(34)
  let err = 1650.0 - mv
  let cmd = #FN_pid_step(err, 0.001)
  let active = cmd > 0.0
  gpio.write(2, active)
}
"#;
        let prog = parse_program(src).expect("parse rt esp32 program");
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out_dir = std::env::temp_dir().join(format!("aion_esp32_rt_test_{uniq}"));
        let opts = Esp32BuildOptions {
            app_name: "robot_ctrl".to_string(),
            chip: Esp32Chip::Esp32s3,
            out_dir: out_dir.clone(),
            generate_only: true,
            flash: false,
            port: None,
        };
        let res = generate_esp32_project(&prog, &opts).expect("generate esp32 rt");
        assert!(res.ok);
        assert_eq!(res.jobs, 1);
        assert_eq!(res.rt_jobs, 1);

        let c_code = fs::read_to_string(&res.main_c).unwrap();
        assert!(c_code.contains("#include \"esp_task_wdt.h\""));
        assert!(c_code.contains("static double aion_fn_FN_pid_step(double err, double kp)"));
        assert!(c_code.contains("static void aion_fn_FN_estop(int32_t code)"));
        assert!(c_code.contains("esp_task_wdt_add(NULL);"));
        assert!(c_code.contains("esp_task_wdt_reset();"));
        assert!(c_code.contains("if (aion_elapsed_us > (int64_t)800)"));
        assert!(c_code.contains("aion_fn_FN_estop(1);"));
        assert!(c_code.contains("vTaskDelayUntil(&aion_last_wake, pdMS_TO_TICKS(2));"));
        assert!(c_code.contains("xTaskCreatePinnedToCore(aion_job_JOB_ctrl, \"aion_job_JOB_ctrl\", 4096, NULL, 20, NULL, 1);"));

        let _ = fs::remove_dir_all(&out_dir);
    }
}
