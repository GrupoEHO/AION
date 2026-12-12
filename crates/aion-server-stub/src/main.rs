use std::env;
use std::process;
use std::sync::Arc;

use aion_ext::ExtRegistry;
use aion_ext_crypto::CryptoPlugin;
use aion_ext_fs::FsPlugin;
use aion_ext_http::HttpPlugin;
use aion_ext_sqlite::SqlitePlugin;
use aion_runtime_net::{read_self_bundle, run_bundled_server_cli};

fn build_sdk_registry() -> Result<ExtRegistry, String> {
    let mut reg = ExtRegistry::new();
    reg.register_plugin(Arc::new(CryptoPlugin::new()))
        .map_err(|e| format!("failed to register crypto plugin: {e}"))?;
    reg.register_plugin(Arc::new(HttpPlugin::new()))
        .map_err(|e| format!("failed to register http plugin: {e}"))?;
    reg.register_plugin(Arc::new(FsPlugin::new()))
        .map_err(|e| format!("failed to register fs plugin: {e}"))?;
    reg.register_plugin(Arc::new(SqlitePlugin::new()))
        .map_err(|e| format!("failed to register sqlite plugin: {e}"))?;
    Ok(reg)
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let bundle = match read_self_bundle() {
        Ok(Some(b)) => b,
        Ok(None) => {
            eprintln!(
                "{{\"ok\":false,\"error\":\"aion-server-stub has no appended AIONBIN1 bundle; build one with `aion build server <app.aion>`\"}}"
            );
            process::exit(2);
        }
        Err(e) => {
            eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
            process::exit(1);
        }
    };

    let reg = match build_sdk_registry() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
            process::exit(1);
        }
    };

    if let Err(e) = run_bundled_server_cli(bundle, reg, &args) {
        eprintln!("{{\"ok\":false,\"error\":\"{e}\"}}");
        process::exit(1);
    }
}
