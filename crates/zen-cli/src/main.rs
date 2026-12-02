//! `zen` CLI: serve / doctor / migrate-store / check-config.
//!
//! `serve` starts the public API and the loopback admin panel; `doctor`
//! validates the config, probes every slot's `/models` endpoint with a
//! supplied key and runs local self-tests; both `doctor` and `check-config`
//! exit non-zero on failures so they can gate a deploy.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use serde_json::json;
use sha2::{Digest, Sha256};
use zen_core::config::Config;
use zen_core::doctor::{local_checks, run_doctor, DoctorReport, HttpProber};
use zen_core::store::safe_image_name;

#[derive(Parser, Debug)]
#[command(
    name = "zen",
    version = zen_core::VERSION,
    about = "JanitorAI Zen companion: OpenAI-compatible proxy, image intake, store and diagnostics"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Start the public API listener and the loopback control panel.
    Serve {
        /// Public listen port (overrides PORT).
        #[arg(long)]
        port: Option<u16>,
        /// Public bind address (default 0.0.0.0).
        #[arg(long)]
        bind: Option<String>,
        /// Loopback admin port (overrides ADMIN_PORT).
        #[arg(long)]
        admin_port: Option<u16>,
        /// Admin bind address (default 127.0.0.1).
        #[arg(long)]
        admin_bind: Option<String>,
    },
    /// Validate config, probe each slot's /models, run local self-tests.
    Doctor {
        /// Provider API key used for the /models probes.
        #[arg(long, conflicts_with = "key_stdin")]
        key: Option<String>,
        /// Read the provider API key from stdin.
        #[arg(long)]
        key_stdin: bool,
        /// Probe only this slot.
        #[arg(long)]
        slot: Option<String>,
        /// Print the full report as JSON.
        #[arg(long)]
        json: bool,
        /// Skip network probes (config/store/transform checks only).
        #[arg(long)]
        no_probe: bool,
    },
    /// Verify (and optionally clean) a pre-existing flat image store.
    MigrateStore {
        /// Report only; never modify the store.
        #[arg(long, default_value_t = false)]
        dry_run: bool,
        /// Remove orphaned `.json` sidecars (requires --apply).
        #[arg(long)]
        prune_sidecars: bool,
        /// Actually apply the requested changes.
        #[arg(long)]
        apply: bool,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Parse + validate the effective configuration and print the route map.
    CheckConfig {
        /// Print the effective config as JSON.
        #[arg(long)]
        json: bool,
    },
}

fn init_tracing(log_level: &str) {
    use tracing_subscriber::EnvFilter;
    let filter = std::env::var("RUST_LOG")
        .ok()
        .or_else(|| Some(log_level.to_ascii_lowercase()))
        .unwrap_or_else(|| "info".to_string());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(filter))
        .with_target(false)
        .compact()
        .try_init();
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("zen: cannot start tokio runtime: {}", e);
            return ExitCode::FAILURE;
        }
    };
    match cli.command {
        Command::Serve {
            port,
            bind,
            admin_port,
            admin_bind,
        } => {
            let mut cfg = match Config::from_env() {
                Ok(cfg) => cfg,
                Err(e) => {
                    eprintln!("zen serve: invalid configuration: {}", e);
                    return ExitCode::FAILURE;
                }
            };
            if let Some(port) = port {
                cfg.port = port;
            }
            if let Some(bind) = bind {
                cfg.bind = bind;
            }
            if let Some(admin_port) = admin_port {
                cfg.admin_port = admin_port;
            }
            if let Some(admin_bind) = admin_bind {
                cfg.admin_bind = admin_bind;
            }
            init_tracing(&cfg.log_level);
            match runtime.block_on(zen_server::serve(cfg)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("zen serve: {:#}", e);
                    ExitCode::FAILURE
                }
            }
        }
        Command::CheckConfig { json } => check_config(json),
        Command::Doctor {
            key,
            key_stdin,
            slot,
            json,
            no_probe,
        } => {
            let key = if key_stdin {
                let mut buffer = String::new();
                if std::io::stdin().read_to_string(&mut buffer).is_err() {
                    eprintln!("zen doctor: could not read key from stdin");
                    return ExitCode::FAILURE;
                }
                let trimmed = buffer.trim().to_string();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            } else {
                key
            };
            match Config::from_env() {
                Ok(cfg) => {
                    init_tracing(&cfg.log_level);
                    let prober = HttpProber::new();
                    let report = runtime.block_on(run_doctor(
                        &cfg,
                        key.as_deref(),
                        slot.as_deref(),
                        if no_probe { None } else { Some(&prober) },
                    ));
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&report).unwrap_or_default()
                        );
                    } else {
                        print_doctor(&report);
                    }
                    if report.ok {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(2)
                    }
                }
                Err(e) => {
                    eprintln!("zen doctor: invalid configuration: {}", e);
                    ExitCode::FAILURE
                }
            }
        }
        Command::MigrateStore {
            dry_run,
            prune_sidecars,
            apply,
            json,
        } => migrate_store(dry_run || !apply, prune_sidecars, json),
    }
}

fn check_config(json: bool) -> ExitCode {
    match Config::from_env() {
        Ok(cfg) => {
            let checks = local_checks(&cfg);
            let failures: Vec<_> = checks.iter().filter(|c| !c.ok).collect();
            if json {
                let value = json!({
                    "ok": failures.is_empty(),
                    "v": zen_core::VERSION,
                    "flags": {
                        "model_routing": cfg.model_routing,
                        "error_enrich": cfg.error_enrich,
                        "image_intake": cfg.image_intake,
                        "debug_ring": cfg.debug_ring,
                    },
                    "slots": cfg.upstreams.iter().map(|s| json!({
                        "slot": s.name, "base": s.base, "paths": s.paths,
                        "key_prefix": s.key_prefix, "model_prefixes": s.model_prefixes,
                        "session_header": s.session_header,
                    })).collect::<Vec<_>>(),
                    "warnings": cfg.warnings(),
                    "checks": checks,
                    "store": {
                        "dir": cfg.image_dir.display().to_string(),
                        "quota_bytes": cfg.image_dir_max_bytes,
                        "public_host": cfg.image_public_host,
                    },
                    "ports": {"public": cfg.port, "admin": cfg.admin_port},
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                );
            } else {
                println!("JanitorAI Zen v{} configuration", zen_core::VERSION);
                println!("  public listener: {}:{}", cfg.bind, cfg.port);
                println!("  admin listener:  {}:{}", cfg.admin_bind, cfg.admin_port);
                println!("  default slot:    {}", cfg.default_provider);
                println!(
                    "  model routing:   {}",
                    if cfg.model_routing { "ON" } else { "off" }
                );
                println!("\nRoute map:");
                for slot in &cfg.upstreams {
                    println!(
                        "  {:<10} {:<45} paths={} session={}",
                        slot.name,
                        slot.base,
                        slot.paths.join(","),
                        slot.session_header
                    );
                }
                println!(
                    "\nStore: {} (quota {} bytes)",
                    cfg.image_dir.display(),
                    cfg.image_dir_max_bytes
                );
                let warnings = cfg.warnings();
                if warnings.is_empty() {
                    println!("\nWarnings: none");
                } else {
                    println!("\nWarnings:");
                    for warning in warnings {
                        println!("  - {}", warning);
                    }
                }
                for check in &checks {
                    println!(
                        "  [{}] {}: {}",
                        if check.ok { "ok" } else { "FAIL" },
                        check.name,
                        check.detail
                    );
                }
            }
            if failures.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            }
        }
        Err(e) => {
            eprintln!("zen check-config: invalid configuration: {}", e);
            ExitCode::FAILURE
        }
    }
}

fn print_doctor(report: &DoctorReport) {
    println!("JanitorAI Zen doctor v{}", report.version);
    println!("\nRoute map:");
    for slot in &report.route_map {
        println!(
            "  {:<10} {:<48} paths={} session={}",
            slot["slot"].as_str().unwrap_or("?"),
            slot["base"].as_str().unwrap_or("?"),
            slot["paths"]
                .as_array()
                .map(|p| p
                    .iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(","))
                .unwrap_or_default(),
            slot["session_header"].as_bool().unwrap_or(false)
        );
    }
    println!();
    for check in &report.checks {
        println!(
            "  [{}] {:<22} {}",
            if check.ok { "ok" } else { "FAIL" },
            check.name,
            check.detail
        );
    }
    if !report.warnings.is_empty() {
        println!("\nWarnings:");
        for warning in &report.warnings {
            println!("  - {}", warning);
        }
    }
    let failed = report.failed().len();
    println!(
        "\n{}",
        if report.ok {
            "doctor: all checks passed".to_string()
        } else {
            format!("doctor: {} check(s) failed", failed)
        }
    );
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

fn migrate_store(dry_run: bool, prune_sidecars: bool, json: bool) -> ExitCode {
    let cfg = match Config::from_env() {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("zen migrate-store: invalid configuration: {}", e);
            return ExitCode::FAILURE;
        }
    };
    let dir = &cfg.image_dir;
    if !dir.is_dir() {
        eprintln!(
            "zen migrate-store: image store {} does not exist (nothing to migrate)",
            dir.display()
        );
        return ExitCode::from(2);
    }
    let mut images = 0u64;
    let mut bytes = 0u64;
    let mut sidecars = 0u64;
    let mut invalid: Vec<String> = Vec::new();
    let mut orphans: Vec<String> = Vec::new();
    let mut hashes: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    let mut names: std::collections::HashSet<String> = std::collections::HashSet::new();

    let entries = walkdir::WalkDir::new(dir)
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok());
    let mut sidecar_names: Vec<(String, String)> = Vec::new();
    for entry in entries {
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".json") {
            sidecars += 1;
            let base = name.trim_end_matches(".json").to_string();
            sidecar_names.push((name, base));
            continue;
        }
        if !safe_image_name(&name) {
            invalid.push(name);
            continue;
        }
        images += 1;
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        bytes += meta.len();
        names.insert(name.clone());
        if let Ok(hash) = sha256_file(entry.path()) {
            hashes.entry(hash).or_default().push(name);
        }
    }
    for (sidecar, base) in &sidecar_names {
        if !names.contains(base) {
            orphans.push(sidecar.clone());
        }
    }
    let duplicates: Vec<Vec<String>> = hashes
        .into_iter()
        .filter(|(_, names)| names.len() > 1)
        .map(|(_, names)| names)
        .collect();
    let dedupe_saved_bytes: u64 = duplicates
        .iter()
        .map(|dupes| {
            let sample = dir.join(&dupes[0]);
            std::fs::metadata(sample)
                .map(|m| m.len() * (dupes.len() as u64 - 1))
                .unwrap_or(0)
        })
        .sum();

    let mut removed = Vec::new();
    if !dry_run && prune_sidecars {
        for orphan in &orphans {
            let path = dir.join(orphan);
            if std::fs::remove_file(&path).is_ok() {
                removed.push(orphan.clone());
            }
        }
    }
    if !dry_run {
        let store = zen_core::store::ImageStore::new(
            dir.clone(),
            cfg.image_public_host.clone(),
            cfg.image_dir_max_bytes,
            cfg.image_intake_max_bytes,
        );
        let stats = store.rebuild_dedupe_index();
        if json {
            println!(
                "{{\"dedupe_index_rebuilt\": true, \"indexed_blobs\": {}}}",
                stats.indexed_blobs
            );
        } else {
            println!(
                "rebuilt dedupe index ({} unique blobs)",
                stats.indexed_blobs
            );
        }
    }

    if json {
        let report = json!({
            "ok": true,
            "dry_run": dry_run,
            "dir": dir.display().to_string(),
            "images": images,
            "bytes": bytes,
            "sidecars": sidecars,
            "invalid_names": invalid,
            "orphan_sidecars": orphans,
            "duplicate_groups": duplicates,
            "dedupe_saved_bytes": dedupe_saved_bytes,
            "removed": removed,
            "note": "v3 keeps the flat store layout; migration verifies/cleans only",
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
    } else {
        println!("Store migration check (v3 flat store is already compatible)");
        println!("  dir:        {}", dir.display());
        println!("  images:     {}", images);
        println!("  bytes:      {}", bytes);
        println!("  sidecars:   {}", sidecars);
        println!(
            "  duplicates: {} group(s), ~{} bytes reclaimable",
            duplicates.len(),
            dedupe_saved_bytes
        );
        println!("  invalid:    {}", invalid.len());
        for name in &invalid {
            println!("    - invalid name: {}", name);
        }
        println!("  orphan sidecars: {}", orphans.len());
        for name in &orphans {
            println!("    - {}", name);
        }
        if dry_run {
            println!("\n(dry run: no changes; pass --apply --prune-sidecars to clean orphans)");
        } else {
            println!("\nremoved {} orphan sidecar(s)", removed.len());
        }
    }
    ExitCode::SUCCESS
}
