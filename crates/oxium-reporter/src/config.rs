use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArtifactPolicy {
    Never,
    OnFailure,
    EachStep,
    Always,
}

impl ArtifactPolicy {
    pub fn should_capture_each_step(self) -> bool {
        matches!(self, Self::EachStep)
    }

    pub fn should_flush(self, test_passed: bool) -> bool {
        match self {
            Self::Never => false,
            Self::OnFailure => !test_passed,
            Self::EachStep | Self::Always => true,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReporterFormat {
    Console,
    Html,
    Junit,
    Json,
    Github,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReportingConfig {
    #[serde(default = "default_output_dir")]
    pub output_dir: String,
    #[serde(default = "default_formats")]
    pub formats: Vec<ReporterFormat>,
    #[serde(default = "default_on_failure")]
    pub screenshots: ArtifactPolicy,
    #[serde(default = "default_on_failure")]
    pub video: ArtifactPolicy,
    #[serde(default = "default_on_failure")]
    pub trace: ArtifactPolicy,
    #[serde(default = "default_on_failure")]
    pub hierarchy: ArtifactPolicy,
    #[serde(default = "default_on_failure")]
    pub network_har: ArtifactPolicy,
    #[serde(default = "default_ring_secs")]
    pub ring_buffer_secs: u64,
    #[serde(default = "default_max_frames")]
    pub max_ring_frames: usize,
}

impl Default for ReportingConfig {
    fn default() -> Self {
        Self {
            output_dir: default_output_dir(),
            formats: default_formats(),
            screenshots: ArtifactPolicy::OnFailure,
            video: ArtifactPolicy::OnFailure,
            trace: ArtifactPolicy::OnFailure,
            hierarchy: ArtifactPolicy::OnFailure,
            network_har: ArtifactPolicy::OnFailure,
            ring_buffer_secs: default_ring_secs(),
            max_ring_frames: default_max_frames(),
        }
    }
}

fn default_output_dir() -> String {
    "reports".into()
}
fn default_formats() -> Vec<ReporterFormat> {
    vec![
        ReporterFormat::Console,
        ReporterFormat::Html,
        ReporterFormat::Junit,
        ReporterFormat::Json,
    ]
}
fn default_on_failure() -> ArtifactPolicy {
    ArtifactPolicy::OnFailure
}
fn default_ring_secs() -> u64 {
    20
}
fn default_max_frames() -> usize {
    120
}
