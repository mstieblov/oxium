use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use oxium_adb::{AdbClient, generate_android_network_security_config_xml};
use oxium_core::{OxiumConfig, OxiumSession, TargetDevice};
use oxium_ios::IosDeviceManager;
use oxium_mcp::{McpProfile, OxiumMcpServer};
use oxium_netmock::{
    MitmCa, NetworkMode, WireMockMapping, WireMockRequestPattern, WireMockResponseDef,
    WireMockStore,
};
use oxium_protocol::AtomicAction;
use oxium_recorder::{CausalRecorder, SpecLanguage};
use serde_json::json;

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
enum CliLang {
    Auto,
    Py,
    Ts,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
enum CliRunner {
    Auto,
    Pytest,
    Vitest,
    Gradle,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
enum CliTarget {
    Virtual,
    Android,
    Ios,
}

#[derive(Parser, Debug)]
#[command(
    name = "oxium",
    version,
    arg_required_else_help = true,
    about = "Oxium: High-reliability Rust mobile automation & MITM WireMock engine (Android & iOS)",
    after_help = "\
Examples:
  oxium doctor                                      Validate config, CA, ADB, and iOS simulators
  oxium run --runner auto                           Run pytest, Vitest, or Gradle specs with oxium.toml
  oxium run --runner pytest -- -k test_login        Forward extra args to pytest
  oxium run --runner gradle -- :test                Forward extra args to Gradle (JVM / Java / Kotlin)
  oxium mock-verify --dir tests/mocks               Validate WireMock JSON stubs
  oxium ca-export --out-dir .oxium-cache/ca         Export MITM Root CA cert & key
  oxium android-netsec --res-dir app/src/debug/res  Generate Android network security config
  oxium record --demo                               Run self-contained virtual recorder demo
  oxium record --target android --out tests/flow.py Record live UI + network flow to pytest
  oxium report --dir reports                        Inspect suite report summary
  oxium mcp --profile core --read-only              Start stdio MCP server for AI agents
  oxium help <COMMAND>                              Show detailed usage for a command"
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

    /// Generate Android `res/xml/network_security_config.xml` + `res/raw/oxium_root_ca.pem` for debug/staging builds
    AndroidNetsec {
        /// Target Android `res` directory (e.g. `android/app/src/debug/res`)
        #[arg(short, long, default_value = "android/app/src/debug/res")]
        res_dir: PathBuf,
    },

    /// Record correlated UI touches + MITM network traffic into a Python (`pytest`) or TypeScript (`Vitest`) spec & WireMock stubs
    Record {
        /// Output spec path (`.py` or `.test.ts`)
        #[arg(short, long, default_value = "tests/recorded/test_recorded_flow.py")]
        out: PathBuf,

        /// Output WireMock directory (`mappings/*.json`)
        #[arg(short, long, default_value = "tests/recorded/mocks")]
        mocks_out: PathBuf,

        /// Spec output language (`auto` infers from `--out` extension, or force `py` / `ts`)
        #[arg(long, value_enum, default_value_t = CliLang::Auto)]
        lang: CliLang,

        /// Mobile runtime target (`android`, `ios`, or `virtual`)
        #[arg(long, value_enum, default_value_t = CliTarget::Android)]
        target: CliTarget,

        /// Optional Android ADB serial or iOS XCTest daemon `host:port`
        #[arg(long)]
        device: Option<String>,

        /// Optional max live recording duration in seconds (otherwise stops on Ctrl+C)
        #[arg(long)]
        duration_secs: Option<u64>,

        /// Run a self-contained virtual mobile app recording demo (zero emulator required)
        #[arg(long)]
        demo: bool,
    },

    /// Execute Python (`pytest`), TypeScript (`Vitest`), or JVM (`Gradle`) mobile automation specs with Oxium configuration
    Run {
        /// Test runner selection (`auto`, `pytest`, `vitest`, or `gradle`)
        #[arg(long, value_enum, default_value_t = CliRunner::Auto)]
        runner: CliRunner,

        /// Extra arguments forwarded directly to `pytest`, `vitest`, or `gradle`
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        runner_args: Vec<String>,
    },

    /// Inspect generated Oxium suite report summary (`reports/summary.json`, `index.html`, `junit.xml`)
    Report {
        #[arg(short, long, default_value = "reports")]
        dir: PathBuf,
    },

    /// Start the Oxium Model Context Protocol (MCP) JSON-RPC 2.0 server over stdio for agentic spec writing
    Mcp {
        /// Tool exposure profile: 'all' (all 21 tools) or 'core' (13 core UI/network authoring tools)
        #[arg(long, default_value = "all", value_parser = ["all", "core"])]
        profile: String,
        /// Restrict all host file reads/writes (config, spec output, install, push/pull, baselines) to this directory
        #[arg(long)]
        workspace_root: Option<PathBuf>,
        /// Disable mutating tools (act, lifecycle, device control, stubbing, spec writing) for safe inspection alongside third-party MCP servers
        #[arg(long, default_value_t = false)]
        read_only: bool,
    },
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
                    "[OK] Config       : {} (project='{}', mode={:?}, timeout={}ms, passthrough={})",
                    cli.config.display(),
                    cfg.project.name,
                    cfg.network.mode,
                    cfg.project.default_timeout_ms,
                    cfg.network.passthrough_hosts.len()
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

        Commands::AndroidNetsec { res_dir } => {
            let cache_cert_path = Path::new(".oxium-cache/ca/oxium-root-ca.pem");
            let cache_key_path = Path::new(".oxium-cache/ca/oxium-root-ca-key.pem");
            let ca = MitmCa::load_or_generate(cache_cert_path, cache_key_path)?;
            let xml_dir = res_dir.join("xml");
            let raw_dir = res_dir.join("raw");
            fs::create_dir_all(&xml_dir)?;
            fs::create_dir_all(&raw_dir)?;

            let cert_path = raw_dir.join("oxium_root_ca.pem");
            fs::write(&cert_path, ca.ca_cert_pem())?;

            let xml_path = xml_dir.join("network_security_config.xml");
            let xml = generate_android_network_security_config_xml("oxium_root_ca");
            fs::write(&xml_path, xml)?;

            println!("[OK] Generated Android debug MITM trust assets:");
            println!("     XML  : {}", xml_path.display());
            println!("     Cert : {}", cert_path.display());
            println!(
                "     Tip  : Add `android:networkSecurityConfig=\"@xml/network_security_config\"` to your debug AndroidManifest.xml"
            );
        }

        Commands::Record {
            out,
            mocks_out,
            lang,
            target,
            device,
            duration_secs,
            demo,
        } => {
            let cfg = if cli.config.exists() {
                OxiumConfig::from_file(&cli.config)?
            } else {
                OxiumConfig::default()
            };

            let resolved_lang = match lang {
                CliLang::Py => SpecLanguage::Python,
                CliLang::Ts => SpecLanguage::TypeScript,
                CliLang::Auto => match out.extension().and_then(|e| e.to_str()) {
                    Some("ts") | Some("mts") => SpecLanguage::TypeScript,
                    _ => SpecLanguage::Python,
                },
            };

            let final_out = if lang == CliLang::Ts
                && out == Path::new("tests/recorded/test_recorded_flow.py")
            {
                PathBuf::from("tests/recorded/recorded_flow.test.ts")
            } else {
                out
            };

            let target_dev = if demo || target == CliTarget::Virtual {
                TargetDevice::VirtualLoopback
            } else {
                match target {
                    CliTarget::Android => TargetDevice::Android {
                        serial: device,
                        abstract_socket: "oxium_agent".into(),
                    },
                    CliTarget::Ios => {
                        let addr = device
                            .as_deref()
                            .unwrap_or("127.0.0.1:27951")
                            .parse()?;
                        TargetDevice::Ios { daemon_addr: addr }
                    }
                    CliTarget::Virtual => TargetDevice::VirtualLoopback,
                }
            };

            let session = OxiumSession::connect(cfg.clone(), target_dev).await?;
            if demo {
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
                        json_body: Some(
                            json!({"user": "Principal Engineer", "balance": "$42,000.00"}),
                        ),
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
            }

            session.start_recording().await?;
            if let Some(vctrl) = session.virtual_controller() {
                vctrl
                    .simulate_human_gesture(
                        540,
                        620,
                        AtomicAction::TypeText {
                            text: "sdet@enterprise.io".into(),
                            clear_first: true,
                            ime_action: None,
                        },
                    )
                    .await;
                vctrl
                    .simulate_human_gesture(540, 880, AtomicAction::Tap)
                    .await;
                vctrl
                    .simulate_human_gesture(540, 780, AtomicAction::Tap)
                    .await;
            } else {
                println!(
                    "[REC] Connected to '{}' via MITM proxy {} — interact with the app now (press Ctrl+C to finish)...",
                    session.handshake().device_id,
                    session.proxy().proxy_url()
                );
                if let Some(secs) = duration_secs {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
                        _ = tokio::signal::ctrl_c() => {}
                    }
                } else {
                    tokio::signal::ctrl_c().await?;
                }
            }

            let touches = session.stop_recording().await?;
            let exchanges = session.store().captured_exchanges();
            let stem = final_out
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("test_recorded_flow")
                .trim_end_matches(".test")
                .trim_end_matches(".spec");

            let recorder = CausalRecorder::new(cfg.network.redact_headers);
            let artifacts = recorder.correlate_and_generate(stem, touches, exchanges);
            let written = recorder.write_to_disk_with_lang(
                &artifacts,
                &final_out,
                &mocks_out,
                resolved_lang,
            )?;
            println!(
                "[OK] Recorded {} causal UI steps & {} MITM WireMock stub(s) ({:?}):",
                artifacts.steps.len(),
                artifacts.wiremock_mappings.len(),
                resolved_lang
            );
            for p in written {
                println!("     -> {}", p.display());
            }
        }

        Commands::Run {
            runner,
            runner_args,
        } => {
            let selected_runner = match runner {
                CliRunner::Vitest => CliRunner::Vitest,
                CliRunner::Pytest => CliRunner::Pytest,
                CliRunner::Gradle => CliRunner::Gradle,
                CliRunner::Auto => {
                    if runner_args.iter().any(|a| {
                        a.ends_with(".ts") || a.ends_with(".mts") || a.contains("packages/oxium/")
                    }) {
                        CliRunner::Vitest
                    } else if runner_args.iter().any(|a| {
                        a.ends_with(".java")
                            || a.ends_with(".kt")
                            || a.contains("packages/oxium-jvm")
                            || a.contains("packages/oxium-kotlin")
                    }) {
                        CliRunner::Gradle
                    } else {
                        CliRunner::Pytest
                    }
                }
            };

            if matches!(selected_runner, CliRunner::Gradle) {
                let gradle_bin = if Path::new("gradlew").exists() && !cfg!(windows) {
                    "./gradlew"
                } else if Path::new("gradlew.bat").exists() && cfg!(windows) {
                    "gradlew.bat"
                } else {
                    "gradle"
                };
                let mut cmd = tokio::process::Command::new(gradle_bin);
                cmd.env("OXIUM_CONFIG", &cli.config);
                if runner_args.is_empty() {
                    cmd.args(["-p", "packages/oxium-jvm", "test"]);
                } else {
                    cmd.args(&runner_args);
                }
                let status = cmd.status().await?;
                if !status.success() {
                    return Err(format!("gradle exited with status {status}").into());
                }
            } else if matches!(selected_runner, CliRunner::Vitest) {
                let vitest_bin = if cfg!(windows) {
                    "vitest.cmd"
                } else {
                    "vitest"
                };
                let local_vitest = Path::new("packages/oxium/node_modules/.bin").join(vitest_bin);
                let root_vitest = Path::new("node_modules/.bin").join(vitest_bin);
                let resolve_bin = |rel: &Path| -> std::io::Result<std::path::PathBuf> {
                    if cfg!(windows) {
                        Ok(std::env::current_dir()?.join(rel))
                    } else {
                        fs::canonicalize(rel)
                    }
                };
                let mut cmd = if root_vitest.exists() {
                    let mut c = tokio::process::Command::new(resolve_bin(&root_vitest)?);
                    c.arg("run");
                    c
                } else if local_vitest.exists() {
                    let mut c = tokio::process::Command::new(resolve_bin(&local_vitest)?);
                    if runner_args.is_empty() {
                        c.current_dir("packages/oxium");
                    }
                    c.arg("run");
                    c
                } else {
                    let npx_bin = if cfg!(windows) { "npx.cmd" } else { "npx" };
                    let mut c = tokio::process::Command::new(npx_bin);
                    c.args(["vitest", "run"]);
                    c
                };
                cmd.env("OXIUM_CONFIG", &cli.config);
                cmd.args(&runner_args);
                let status = cmd.status().await?;
                if !status.success() {
                    return Err(format!("vitest exited with status {status}").into());
                }
            } else {
                let venv_pytest = if cfg!(windows) {
                    Path::new(".venv/Scripts/pytest.exe")
                } else {
                    Path::new(".venv/bin/pytest")
                };
                let mut cmd = if venv_pytest.exists() {
                    tokio::process::Command::new(venv_pytest)
                } else if Path::new(".venv").exists() {
                    let mut c = tokio::process::Command::new("uv");
                    c.args(["run", "pytest"]);
                    c
                } else {
                    tokio::process::Command::new("pytest")
                };
                cmd.env("OXIUM_CONFIG", &cli.config);
                cmd.args(&runner_args);
                let status = cmd.status().await?;
                if !status.success() {
                    return Err(format!("pytest exited with status {status}").into());
                }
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
            let raw = fs::read_to_string(&summary_path)?;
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

        Commands::Mcp {
            profile,
            workspace_root,
            read_only,
        } => {
            let mcp_profile = if profile == "core" {
                McpProfile::Core
            } else {
                McpProfile::All
            };
            let mut mcp =
                OxiumMcpServer::with_profile(&cli.config, mcp_profile).with_read_only(read_only);
            if let Some(root) = workspace_root {
                mcp = mcp.with_workspace_root(root);
            }
            mcp.serve_stdio().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn help_lists_all_commands_and_usage() {
        let mut cmd = Cli::command();
        let help = cmd.render_help().to_string();
        for sub in [
            "doctor",
            "mock-verify",
            "ca-export",
            "android-netsec",
            "record",
            "run",
            "report",
            "mcp",
            "help",
        ] {
            assert!(help.contains(sub), "help output missing subcommand `{sub}`");
        }
        assert!(help.contains("Examples:"));
        assert!(help.contains("oxium help <COMMAND>"));
    }

    #[test]
    fn help_subcommand_parses() {
        let parsed = Cli::try_parse_from(["oxium", "help"]);
        assert!(parsed.is_err());
        let err = parsed.unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayHelp);
    }
}
