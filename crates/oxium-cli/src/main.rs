use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use oxium_adb::AdbClient;
use oxium_core::{OxiumConfig, OxiumSession, TargetDevice};
use oxium_ios::IosDeviceManager;
use oxium_mcp::OxiumMcpServer;
use oxium_netmock::{
    MitmCa, NetworkMode, WireMockMapping, WireMockRequestPattern, WireMockResponseDef,
    WireMockStore,
};
use oxium_protocol::AtomicAction;
use oxium_recorder::CausalRecorder;
use serde_json::json;

#[derive(Parser, Debug)]
#[command(
    name = "oxium",
    version,
    about = "Oxium: High-reliability Rust mobile automation & MITM WireMock engine (Android & iOS)"
)]
struct Cli {
    /// Path to declarative project config
    #[arg(short, long, default_value = "oxium.toml")]
    config: PathBuf,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Check host environment, ADB server, iOS Simulators, config, and MITM CA health
    Doctor,

    /// Validate WireMock JSON stub mappings (`mappings/*.json`) before local or CI execution
    MockVerify {
        /// Directory containing WireMock JSON files or `mappings/` + `__files/`
        #[arg(short, long, default_value = "tests/mocks")]
        dir: PathBuf,
    },

    /// Export Oxium's MITM Root CA (`ca.pem` & `ca.key`) for device / simulator trust inspection
    CaExport {
        #[arg(short, long, default_value = ".oxium-cache/ca")]
        out_dir: PathBuf,
    },

    /// Record correlated UI touches + MITM network traffic into a `pytest` spec & WireMock JSON stubs
    Record {
        /// Output Python pytest spec path
        #[arg(short, long, default_value = "tests/recorded/test_recorded_flow.py")]
        out: PathBuf,

        /// Output WireMock directory (`mappings/*.json`)
        #[arg(short, long, default_value = "tests/recorded/mocks")]
        mocks_out: PathBuf,

        /// Run a self-contained virtual mobile app recording demo (zero emulator required)
        #[arg(long)]
        demo: bool,
    },

    /// Execute Python `pytest` mobile automation specs with Oxium configuration
    Run {
        /// Extra arguments forwarded directly to `pytest`
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        pytest_args: Vec<String>,
    },

    /// Inspect generated Oxium suite report summary (`reports/summary.json`, `index.html`, `junit.xml`)
    Report {
        #[arg(short, long, default_value = "reports")]
        dir: PathBuf,
    },

    /// Start the Oxium Model Context Protocol (MCP) JSON-RPC 2.0 server over stdio for agentic spec writing
    Mcp,
}

#[tokio::main]
async fn main() -> ExitCode {
    // Always route tracing diagnostics to stderr so `oxium mcp` stdout remains pure JSON-RPC 2.0
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    let cli = Cli::parse();
    match run_cmd(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run_cmd(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    match cli.command {
        Commands::Doctor => {
            println!("Oxium Doctor v{}", env!("CARGO_PKG_VERSION"));
            println!("--------------------------------------------------");

            if cli.config.exists() {
                let cfg = OxiumConfig::from_file(&cli.config)?;
                println!(
                    "[OK] Config       : {} (project='{}', mode={:?}, timeout={}ms)",
                    cli.config.display(),
                    cfg.project.name,
                    cfg.network.mode,
                    cfg.project.default_timeout_ms
                );
            } else {
                println!(
                    "[--] Config       : {} not found (using defaults)",
                    cli.config.display()
                );
            }

            let ca = MitmCa::generate()?;
            let _ = ca.server_config_for_host("api.example.com")?;
            println!("[OK] MITM TLS CA  : ECDSA P-256 dynamic certificate minter operational");

            let adb = AdbClient::default();
            match adb.list_devices().await {
                Ok(devices) => {
                    println!(
                        "[OK] Android ADB  : connected to {} ({} device(s) visible)",
                        adb.server_addr(),
                        devices.len()
                    );
                    for d in devices {
                        println!(
                            "     - {} [{}] model={}",
                            d.serial,
                            d.state,
                            d.model.as_deref().unwrap_or("unknown")
                        );
                    }
                }
                Err(_) => {
                    println!(
                        "[--] Android ADB  : adbd not running on {} (VirtualLoopback available)",
                        adb.server_addr()
                    );
                }
            }

            if IosDeviceManager::is_host_supported() {
                let ios = IosDeviceManager;
                match ios.list_simulators().await {
                    Ok(sims) => println!(
                        "[OK] iOS simctl   : {} available simulator(s)",
                        sims.len()
                    ),
                    Err(e) => println!("[--] iOS simctl   : {e}"),
                }
            } else {
                println!("[--] iOS simctl   : Linux host detected (iOS execution requires macOS)");
            }
        }

        Commands::MockVerify { dir } => {
            let store = WireMockStore::new(NetworkMode::Hermetic);
            if !dir.exists() {
                return Err(format!("WireMock directory '{}' does not exist", dir.display()).into());
            }
            let count = store.load_wiremock_dir(&dir)?;
            println!(
                "[OK] Verified {count} WireMock mapping(s) in {}",
                dir.display()
            );
        }

        Commands::CaExport { out_dir } => {
            let ca = MitmCa::generate()?;
            let cert_path = out_dir.join("oxium-root-ca.pem");
            let key_path = out_dir.join("oxium-root-ca-key.pem");
            ca.write_ca_pem_files(&cert_path, &key_path)?;
            println!("[OK] Exported Oxium MITM Root CA:");
            println!("     Cert : {}", cert_path.display());
            println!("     Key  : {}", key_path.display());
        }

        Commands::Record {
            out,
            mocks_out,
            demo,
        } => {
            let cfg = if cli.config.exists() {
                OxiumConfig::from_file(&cli.config)?
            } else {
                OxiumConfig::default()
            };

            if !demo {
                return Err(
                    "No physical/emulator device attached; pass `--demo` to run the live VirtualDevice causal recording pipeline"
                        .into(),
                );
            }

            let session = OxiumSession::connect(cfg.clone(), TargetDevice::VirtualLoopback).await?;
            session.store().register_dynamic_stub(WireMockMapping {
                id: Some("demo-login".into()),
                name: None,
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("POST".into()),
                    url_path: Some("/v1/auth/login".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    json_body: Some(json!({"user": "Principal Engineer", "balance": "$42,000.00"})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })?;
            session.store().register_dynamic_stub(WireMockMapping {
                id: Some("demo-pay".into()),
                name: None,
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("POST".into()),
                    url_path: Some("/v2/payments".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    json_body: Some(json!({"message": "Payment confirmed"})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })?;

            session.start_recording().await?;
            let vctrl = session.virtual_controller().unwrap();
            vctrl
                .simulate_human_gesture(
                    540,
                    620,
                    AtomicAction::TypeText {
                        text: "sdet@enterprise.io".into(),
                        clear_first: true,
                    },
                )
                .await;
            vctrl
                .simulate_human_gesture(540, 880, AtomicAction::Tap)
                .await;
            vctrl
                .simulate_human_gesture(540, 780, AtomicAction::Tap)
                .await;

            let touches = session.stop_recording().await?;
            let exchanges = session.store().captured_exchanges();
            let stem = out
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("test_recorded_flow");

            let recorder = CausalRecorder::new(cfg.network.redact_headers);
            let artifacts = recorder.correlate_and_generate(stem, touches, exchanges);
            let written = recorder.write_to_disk(&artifacts, &out, &mocks_out)?;
            println!(
                "[OK] Recorded {} causal UI steps & {} MITM WireMock stub(s):",
                artifacts.steps.len(),
                artifacts.wiremock_mappings.len()
            );
            for p in written {
                println!("     -> {}", p.display());
            }
        }

        Commands::Run { pytest_args } => {
            let venv_pytest = Path::new(".venv/bin/pytest");
            let mut cmd = if venv_pytest.exists() {
                tokio::process::Command::new(venv_pytest)
            } else {
                let mut c = tokio::process::Command::new("pytest");
                if Path::new(".venv").exists() {
                    c = tokio::process::Command::new("uv");
                    c.args(["run", "pytest"]);
                }
                c
            };
            cmd.env("OXIUM_CONFIG", &cli.config);
            cmd.args(&pytest_args);
            let status = cmd.status().await?;
            if !status.success() {
                return Err(format!("pytest exited with status {status}").into());
            }
        }

        Commands::Report { dir } => {
            let summary_path = dir.join("summary.json");
            if !summary_path.exists() {
                return Err(format!(
                    "No report summary found at {} (run `oxium run` first)",
                    summary_path.display()
                )
                .into());
            }
            let raw = std::fs::read_to_string(&summary_path)?;
            let val: serde_json::Value = serde_json::from_str(&raw)?;
            println!(
                "Oxium Suite Report ({}): total={} passed={} failed={}",
                dir.display(),
                val["summary"]["tests"],
                val["summary"]["passed"],
                val["summary"]["failed"]
            );
            for fname in ["index.html", "junit.xml", "summary.json"] {
                let p = dir.join(fname);
                if p.exists() {
                    println!("  [OK] {}", p.display());
                }
            }
        }

        Commands::Mcp => {
            let mut mcp = OxiumMcpServer::new(&cli.config);
            mcp.serve_stdio().await?;
        }
    }
    Ok(())
}
