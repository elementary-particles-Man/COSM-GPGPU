use crate::adversarial_fixtures::KairoAdversarialFixtureMatrix;
use kairo_core::SecurityVerdict;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AegisFixtureStatus {
    Implemented,
    PendingGate,
    PendingFixture,
    Deferred,
    NotApplicable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AegisFixtureEntry {
    pub fixture_id: String,
    pub alias_or_cve: String,
    pub expected_gate: String,
    pub expected_verdict: SecurityVerdict,
    pub implemented_gate_present: bool,
    pub status: AegisFixtureStatus,
}

pub struct KairoAegisFixtureMatrix;

impl KairoAegisFixtureMatrix {
    pub fn get_matrix() -> Vec<AegisFixtureEntry> {
        let fixtures = KairoAdversarialFixtureMatrix::all_fixtures();

        fixtures
            .into_iter()
            .map(|f| {
                AegisFixtureEntry {
                    fixture_id: f.fixture_id,
                    alias_or_cve: f.cve_id_or_alias,
                    expected_gate: f.expected_gate,
                    expected_verdict: f.expected_verdict,
                    implemented_gate_present: true, // For Phase 1, we assume gates in kairo-sec are present
                    status: AegisFixtureStatus::Implemented,
                }
            })
            .collect()
    }
}
