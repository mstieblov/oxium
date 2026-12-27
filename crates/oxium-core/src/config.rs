use std::fs;
use std::path::Path;

use oxium_netmock::{NetworkConditions, NetworkMode};
use oxium_protocol::{QuiescenceMode, default_visual_settle_cap_ms};
use oxium_reporter::ReportingConfig;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum ConfigError {
    #[error("failed to read config {0}: {1}")]
    Io(String, std::io::Error),
    #[error("invalid oxium.toml syntax: {0}")]
    Toml(#[from] toml::de::Error),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OxiumConfig {
    #[serde(default)]
    pub project: ProjectSection,
    #[serde(default)]
    pub app: AppSection,
    #[serde(default)]
    pub network: NetworkSection,
    #[serde(default)]
    pub reporting: ReportingConfig,
    #[serde(default)]
    pub ci: CiSection,
}

impl Default for OxiumConfig {
    fn default() -> Self {
        Self {
            project: ProjectSection::default(),
            app: AppSection::default(),
            network: NetworkSection::default(),
            reporting: ReportingConfig::default(),
            ci: CiSection::default(),
        }
    }
}

impl OxiumConfig {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let p = path.as_ref();
        let content =
            fs::read_to_string(p).map_err(|e| ConfigError::Io(p.display().to_string(), e))?;
        for warning in find_unknown_keys(&content) {
            eprintln!("oxium warning ({}): {warning}", p.display());
        }
        let mut cfg: Self = toml::from_str(&content)?;
        if let Some(parent) = p.parent()
            && !parent.as_os_str().is_empty()
        {
            for dir in &mut cfg.network.wiremock_dirs {
                if !Path::new(dir.as_str()).is_absolute() && !Path::new(dir.as_str()).exists() {
                    let candidate = parent.join(&dir);
                    if candidate.exists() {
                        *dir = candidate.to_string_lossy().into_owned();
                    }
                }
            }
        }
        Ok(cfg)
    }

    /// Loads `OxiumConfig` from an explicit `config_path`, falling back to `OXIUM_CONFIG` env var,
    /// `./oxium.toml`, or `OxiumConfig::default()`, and applies optional `report_dir` / `OXIUM_REPORT_DIR`.
    pub fn load_or_env(
        config_path: Option<&str>,
        report_dir: Option<&str>,
    ) -> Result<Self, ConfigError> {
        let env_cfg = std::env::var("OXIUM_CONFIG").ok();
        let chosen_cfg = config_path
            .filter(|s| !s.is_empty())
            .or_else(|| env_cfg.as_deref().filter(|s| !s.is_empty()));

        let mut cfg = match chosen_cfg {
            Some(p) if Path::new(p).exists() => Self::from_file(p)?,
            _ => {
                if Path::new("oxium.toml").exists() {
                    Self::from_file("oxium.toml")?
                } else {
                    Self::default()
                }
            }
        };

        let env_rep = std::env::var("OXIUM_REPORT_DIR").ok();
        if let Some(dir) = report_dir
            .filter(|s| !s.is_empty())
            .or_else(|| env_rep.as_deref().filter(|s| !s.is_empty()))
        {
            cfg.reporting.output_dir = dir.to_owned();
        }
        Ok(cfg)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectSection {
    #[serde(default = "default_project_name")]
    pub name: String,
    #[serde(default = "default_timeout_ms")]
    pub default_timeout_ms: u64,
    #[serde(default = "default_quiescence_frames")]
    pub quiescence_frames: u8,
    #[serde(default)]
    pub quiescence_mode: QuiescenceMode,
    #[serde(default = "default_visual_settle_cap_ms")]
    pub visual_settle_cap_ms: u64,
}

impl Default for ProjectSection {
    fn default() -> Self {
        Self {
            name: default_project_name(),
            default_timeout_ms: default_timeout_ms(),
            quiescence_frames: default_quiescence_frames(),
            quiescence_mode: QuiescenceMode::default(),
            visual_settle_cap_ms: default_visual_settle_cap_ms(),
        }
    }
}

fn default_project_name() -> String {
    "oxium-app".into()
}
fn default_timeout_ms() -> u64 {
    5_000
}
fn default_quiescence_frames() -> u8 {
    3
}

/// Returns human-readable warnings for unrecognized top-level or `[app]` keys in `oxium.toml`.
pub fn find_unknown_keys(content: &str) -> Vec<String> {
    let Ok(toml::Value::Table(root)) = toml::from_str::<toml::Value>(content) else {
        return Vec::new();
    };
    const KNOWN_ROOT: &[&str] = &["project", "app", "network", "reporting", "ci"];
    const KNOWN_APP: &[&str] = &["android", "ios"];

    let mut warnings = Vec::new();
    for key in root.keys() {
        if !KNOWN_ROOT.contains(&key.as_str()) {
            let hint = match key.as_str() {
                "android" => " (did you mean [app.android]?)",
                "ios" => " (did you mean [app.ios]?)",
                _ => "",
            };
            warnings.push(format!("unknown top-level section/key '[{key}]'{hint} will be ignored"));
        }
    }
    if let Some(toml::Value::Table(app)) = root.get("app") {
        for key in app.keys() {
            if !KNOWN_APP.contains(&key.as_str()) {
                warnings.push(format!("unknown [app] key '{key}' will be ignored"));
            }
        }
    }
    warnings
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppSection {
    #[serde(default)]
    pub android: AndroidAppConfig,
    #[serde(default)]
    pub ios: IosAppConfig,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AndroidAppConfig {
    #[serde(default = "default_pkg")]
    pub package: String,
    #[serde(default)]
    pub apk: String,
    #[serde(default)]
    pub agent_dex_path: String,
    #[serde(default = "default_true")]
    pub clear_state_each_test: bool,
    #[serde(default = "default_true")]
    pub disable_animations: bool,
    /// Runtime permissions automatically granted on session launch / after `clear_state`.
    #[serde(default)]
    pub permissions: Vec<String>,
    /// Optional `am start` intent extras / flags passed when launching the app (e.g. `["--ez", "fake_ads", "true"]`).
    #[serde(default)]
    pub launch_args: Vec<String>,
}

impl Default for AndroidAppConfig {
    fn default() -> Self {
        Self {
            package: default_pkg(),
            apk: String::new(),
            agent_dex_path: String::new(),
            clear_state_each_test: true,
            disable_animations: true,
            permissions: Vec::new(),
            launch_args: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IosAppConfig {
    #[serde(default = "default_pkg")]
    pub bundle_id: String,
    #[serde(default)]
    pub app_path: String,
    #[serde(default)]
    pub xctestrun_path: String,
    #[serde(default = "default_sim_device")]
    pub simulator_device: String,
    #[serde(default = "default_sim_os")]
    pub simulator_os: String,
    /// Privacy permissions automatically granted via `simctl privacy grant` on launch / after `clear_state`.
    #[serde(default)]
    pub permissions: Vec<String>,
}

impl Default for IosAppConfig {
    fn default() -> Self {
        Self {
            bundle_id: default_pkg(),
            app_path: String::new(),
            xctestrun_path: String::new(),
            simulator_device: default_sim_device(),
            simulator_os: default_sim_os(),
            permissions: Vec::new(),
        }
    }
}

fn default_pkg() -> String {
    "com.example.shop".into()
}
fn default_sim_device() -> String {
    "iPhone 16".into()
}
fn default_sim_os() -> String {
    "18.2".into()
}
fn default_true() -> bool {
    true
}

/// Built-in declarative network simulation presets for `[network].conditions_preset` in `oxium.toml`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkConditionPreset {
    /// No artificial delay, caps, or packet loss.
    Normal,
    /// Simulated offline device (returns immediate offline error response).
    Offline,
    /// Legacy 2G/EDGE profile: 400ms latency, 240 kbps down / 120 kbps up.
    Edge,
    /// Slow 3G profile: 250ms latency, 500 kbps down / 250 kbps up, 2% packet loss.
    #[serde(rename = "slow_3g")]
    Slow3g,
    /// Fast 3G profile: 120ms latency, 1,600 kbps down / 750 kbps up.
    #[serde(rename = "fast_3g")]
    Fast3g,
    /// Flaky mobile profile: 150ms latency, 15% deterministic packet loss.
    Lossy,
}

impl NetworkConditionPreset {
    pub fn to_conditions(self) -> NetworkConditions {
        match self {
            Self::Normal => NetworkConditions::default(),
            Self::Offline => NetworkConditions {
                offline: true,
                ..Default::default()
            },
            Self::Edge => NetworkConditions {
                offline: false,
                latency_ms: 400,
                download_kbps: Some(240),
                upload_kbps: Some(120),
                packet_loss_percent: 0,
            },
            Self::Slow3g => NetworkConditions {
                offline: false,
                latency_ms: 250,
                download_kbps: Some(500),
                upload_kbps: Some(250),
                packet_loss_percent: 2,
            },
            Self::Fast3g => NetworkConditions {
                offline: false,
                latency_ms: 120,
                download_kbps: Some(1_600),
                upload_kbps: Some(750),
                packet_loss_percent: 0,
            },
            Self::Lossy => NetworkConditions {
                offline: false,
                latency_ms: 150,
                download_kbps: None,
                upload_kbps: None,
                packet_loss_percent: 15,
            },
        }
    }
}

/// Optional per-field overrides under `[network.conditions]` in `oxium.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct NetworkConditionsConfig {
    #[serde(default)]
    pub offline: Option<bool>,
    #[serde(default)]
    pub latency_ms: Option<u64>,
    #[serde(default)]
    pub download_kbps: Option<u32>,
    #[serde(default)]
    pub upload_kbps: Option<u32>,
    #[serde(default)]
    pub packet_loss_percent: Option<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetworkSection {
    #[serde(default = "default_net_mode")]
    pub mode: NetworkMode,
    #[serde(default)]
    pub wiremock_dirs: Vec<String>,
    #[serde(default)]
    pub passthrough_hosts: Vec<String>,
    /// URL/path patterns excluded from the network quiescence (`in_flight`) gate (e.g. long-poll endpoints).
    #[serde(default)]
    pub idle_ignore_urls: Vec<String>,
    /// Maximum ms to wait for in-flight HTTP calls before each UI action (`0` disables pre-action wait).
    #[serde(default = "default_idle_pre_action_ms")]
    pub idle_pre_action_ms: u64,
    /// Maximum ms to wait for in-flight HTTP calls after each UI action (`0` disables post-action wait).
    #[serde(default = "default_idle_post_action_ms")]
    pub idle_post_action_ms: u64,
    #[serde(default = "default_redact")]
    pub redact_headers: Vec<String>,
    /// Optional built-in baseline network simulation preset (`normal`, `offline`, `edge`, `slow_3g`, `fast_3g`, `lossy`).
    #[serde(default)]
    pub conditions_preset: Option<NetworkConditionPreset>,
    /// Optional explicit `[network.conditions]` overrides applied on top of `conditions_preset`.
    #[serde(default)]
    pub conditions: NetworkConditionsConfig,
}

impl NetworkSection {
    /// Computes the baseline `NetworkConditions` by starting from `conditions_preset` (if set)
    /// and overlaying any explicit `[network.conditions]` fields.
    pub fn effective_conditions(&self) -> NetworkConditions {
        let mut cond = self
            .conditions_preset
            .map_or_else(NetworkConditions::default, NetworkConditionPreset::to_conditions);
        if let Some(offline) = self.conditions.offline {
            cond.offline = offline;
        }
        if let Some(latency_ms) = self.conditions.latency_ms {
            cond.latency_ms = latency_ms;
        }
        if let Some(download_kbps) = self.conditions.download_kbps {
            cond.download_kbps = Some(download_kbps);
        }
        if let Some(upload_kbps) = self.conditions.upload_kbps {
            cond.upload_kbps = Some(upload_kbps);
        }
        if let Some(packet_loss_percent) = self.conditions.packet_loss_percent {
            cond.packet_loss_percent = packet_loss_percent.min(100);
        }
        cond
    }
}

impl Default for NetworkSection {
    fn default() -> Self {
        Self {
            mode: default_net_mode(),
            wiremock_dirs: Vec::new(),
            passthrough_hosts: vec!["127.0.0.1".into(), "localhost".into()],
            idle_ignore_urls: Vec::new(),
            idle_pre_action_ms: default_idle_pre_action_ms(),
            idle_post_action_ms: default_idle_post_action_ms(),
            redact_headers: default_redact(),
            conditions_preset: None,
            conditions: NetworkConditionsConfig::default(),
        }
    }
}

fn default_net_mode() -> NetworkMode {
    NetworkMode::Hybrid
}
fn default_idle_pre_action_ms() -> u64 {
    1_500
}
fn default_idle_post_action_ms() -> u64 {
    500
}
fn default_redact() -> Vec<String> {
    vec![
        "Authorization".into(),
        "Cookie".into(),
        "X-Api-Key".into(),
    ]
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CiSection {
    #[serde(default)]
    pub parallel_workers: String,
    #[serde(default)]
    pub artifacts_on_failure: Vec<String>,
    #[serde(default)]
    pub ring_buffer_video_secs: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_project_section_quiescence_defaults_and_override() {
        let minimal: OxiumConfig = toml::from_str("[project]\nname = \"demo\"\n").unwrap();
        assert_eq!(minimal.project.quiescence_mode, QuiescenceMode::Hybrid);
        assert_eq!(minimal.project.visual_settle_cap_ms, 500);

        let custom: OxiumConfig = toml::from_str(
            "[project]\nquiescence_mode = \"visual\"\nvisual_settle_cap_ms = 800\n",
        )
        .unwrap();
        assert_eq!(custom.project.quiescence_mode, QuiescenceMode::Visual);
        assert_eq!(custom.project.visual_settle_cap_ms, 800);
    }

    #[test]
    fn test_network_section_idle_defaults_and_override() {
        let minimal: OxiumConfig = toml::from_str("[project]\nname = \"demo\"\n").unwrap();
        assert!(minimal.network.idle_ignore_urls.is_empty());
        assert_eq!(minimal.network.idle_pre_action_ms, 1_500);
        assert_eq!(minimal.network.idle_post_action_ms, 500);

        let custom: OxiumConfig = toml::from_str(
            "[network]\nidle_ignore_urls = [\"/v1/poll\", \"*/stream\"]\nidle_pre_action_ms = 0\nidle_post_action_ms = 250\n",
        )
        .unwrap();
        assert_eq!(
            custom.network.idle_ignore_urls,
            vec!["/v1/poll".to_owned(), "*/stream".to_owned()]
        );
        assert_eq!(custom.network.idle_pre_action_ms, 0);
        assert_eq!(custom.network.idle_post_action_ms, 250);
    }

    #[test]
    fn test_network_conditions_preset_and_overrides() {
        let minimal: OxiumConfig = toml::from_str("[project]\nname = \"demo\"\n").unwrap();
        assert_eq!(minimal.network.effective_conditions(), NetworkConditions::default());

        let preset: OxiumConfig = toml::from_str(
            "[network]\nconditions_preset = \"slow_3g\"\n[network.conditions]\nlatency_ms = 320\npacket_loss_percent = 120\n",
        )
        .unwrap();
        let eff = preset.network.effective_conditions();
        assert!(!eff.offline);
        assert_eq!(eff.latency_ms, 320); // explicit override wins
        assert_eq!(eff.download_kbps, Some(500)); // inherited from slow_3g
        assert_eq!(eff.upload_kbps, Some(250));
        assert_eq!(eff.packet_loss_percent, 100); // clamped to 100
    }

    #[test]
    fn test_find_unknown_keys_warns_on_android_top_level_and_app_typos() {
        let warnings = find_unknown_keys(
            r#"
[android]
package = "com.example.app"

[app]
bogus = true

[app.android]
package = "com.example.app"
launch_args = ["--ez", "fake_ads", "true"]
"#,
        );
        assert!(
            warnings.iter().any(|w| w.contains("[android]") && w.contains("[app.android]")),
            "expected [android] hint, got: {warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("bogus")),
            "expected unknown [app] key warning, got: {warnings:?}"
        );
        let parsed: OxiumConfig = toml::from_str(
            r#"
[app.android]
package = "com.example.app"
launch_args = ["--ez", "fake_ads", "true"]
"#,
        )
        .unwrap();
        assert_eq!(
            parsed.app.android.launch_args,
            vec!["--ez", "fake_ads", "true"]
        );
    }
}
