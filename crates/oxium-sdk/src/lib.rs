//! Official Rust umbrella SDK for **Oxium** — deterministic mobile UI & MITM WireMock/WebSocket
//! automation across Native Android (Views/Compose), Native iOS (UIKit/SwiftUI), and React Native.

pub use oxium_adb as adb;
pub use oxium_core as core;
pub use oxium_core::{
    AgentConnection, DeviceLease, DevicePool, OxiumConfig, OxiumError, OxiumSession, TargetDevice,
};
pub use oxium_ios as ios;
pub use oxium_mcp as mcp;
pub use oxium_netmock as netmock;
pub use oxium_protocol as protocol;
pub use oxium_recorder as recorder;
pub use oxium_reporter as reporter;
