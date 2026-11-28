use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KairoAegisMode {
    ObserveOnly,
    Enforce,
    FailClosed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum KairoAegisPressureLevel {
    Normal,
    Elevated,
    Hostile,
    Saturated,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KairoAegisDecision {
    Allow,
    AllowWithLog,
    Quarantine,
    Drop,
    SilentDrop,
    Challenge,
    FailClosed,
    Backpressure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KairoAegisReasonCode {
    InvalidStructure,
    ReplayDetected,
    SequenceRollback,
    SequenceGapExceeded,
    DuplicateSession,
    ProtocolConfusion,
    MalformedLength,
    TruncatedFrame,
    HeaderFooterMismatch,
    OversizedPayload,
    SyntheticCveFixtureHit,
    SourceBudgetExceeded,
    RouteBudgetExceeded,
    GlobalBudgetExceeded,
    OverloadGovernorTriggered,
    VulkanDisabled,
    VulkanUnavailable,
    AegisFailSafeTripped,
    Unknown,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KairoAegisCounters {
    pub accepted: u64,
    pub quarantined: u64,
    pub dropped: u64,
    pub silent_dropped: u64,
    pub fail_closed: u64,
    pub backpressure: u64,
    pub malformed: u64,
    pub replay: u64,
    pub sequence: u64,
    pub cve_fixture_hit: u64,
    pub overload: u64,
    pub unknown: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KairoAegisFailSafeState {
    Armed,
    Tripped,
    Sealed,
    Recoverable,
    ManualResetRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KairoAegisFailSafeTrigger {
    HostilePressure,
    InvariantViolation,
    PanicHook,
    QueueSaturation,
    ReplayStorm,
    MalformedStorm,
    FixtureStorm,
    OverloadCritical,
    InternalError,
    ManualTrip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KairoAegisFailSafeAction {
    SilentDrop,
    CloseManagedIngress,
    StopAccepting,
    DrainAndDiscardQueues,
    SealDiagnostics,
    ManualResetRequired,
}
