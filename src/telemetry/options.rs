//! The `[telemetry]` settings.
use serde::Deserialize;

/// Settings for reports sent to the telemetry server.
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TelemetryOptions {
    /// Whether telemetry is enabled. When false, the server only starts with
    /// [`Options::yes_disable_telemetry`](crate::Options::yes_disable_telemetry).
    pub enabled: bool,
}

impl Default for TelemetryOptions {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl TelemetryOptions {
    pub(crate) fn disabled(&self) -> bool {
        !self.enabled
    }
}
