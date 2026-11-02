//! Run-selected execution limits, independent of authored source and reload.

use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExecutionPolicy {
    pub(crate) cell_cpu_seconds: CellCpuSeconds,
}

impl Default for ExecutionPolicy {
    fn default() -> Self {
        Self {
            cell_cpu_seconds: CellCpuSeconds(exomonad_actor::DEFAULT_CELL_CPU_LIMIT.as_secs()),
        }
    }
}

/// Positive CPU duration representable by the engine's nanosecond accounting.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(try_from = "u64", into = "u64")]
pub(crate) struct CellCpuSeconds(u64);

impl CellCpuSeconds {
    pub(crate) fn duration(self) -> Duration {
        Duration::from_secs(self.0)
    }
}

impl TryFrom<u64> for CellCpuSeconds {
    type Error = tidepool_codegen::execution_cpu::CpuBudgetConfigError;

    fn try_from(seconds: u64) -> Result<Self, Self::Error> {
        tidepool_codegen::execution_cpu::ExecutionCpuBudget::new(Duration::from_secs(seconds))?;
        Ok(Self(seconds))
    }
}

impl From<CellCpuSeconds> for u64 {
    fn from(seconds: CellCpuSeconds) -> Self {
        seconds.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_policy_accepts_positive_seconds_and_refuses_invalid_limits() {
        for seconds in [1, 60, 3600, u64::MAX / 1_000_000_000] {
            let policy: ExecutionPolicy =
                toml::from_str(&format!("cell_cpu_seconds = {seconds:?}")).unwrap();
            assert_eq!(policy.cell_cpu_seconds.duration().as_secs(), seconds);
            let frozen = serde_json::to_value(policy).unwrap();
            assert_eq!(
                serde_json::from_value::<ExecutionPolicy>(frozen).unwrap(),
                policy
            );
        }
        for value in [
            "0",
            "-1",
            "nan",
            "inf",
            "-inf",
            "1.5",
            "18446744074",
            "true",
            "'60'",
        ] {
            assert!(
                toml::from_str::<ExecutionPolicy>(&format!("cell_cpu_seconds = {value}")).is_err(),
                "invalid CPU limit {value}"
            );
        }
        assert!(
            toml::from_str::<ExecutionPolicy>("cell_cpu_seconds = 60\noverride = true").is_err()
        );
        assert!(serde_json::from_value::<ExecutionPolicy>(serde_json::json!({})).is_err());
    }
}
