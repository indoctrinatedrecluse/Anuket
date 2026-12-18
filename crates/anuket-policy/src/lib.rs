//! Execution policy and approval types (§9).
//!
//! Default profile is `Supervised`. The policy engine is the single source of
//! truth for whether a capability may run, requires approval, or is denied.
//! The model must never be able to silently escalate permissions.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionProfile {
    Trusted,
    Supervised,
    Isolated,
}

impl Default for PermissionProfile {
    fn default() -> Self {
        Self::Supervised
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Capability {
    ReadFile,
    WriteFile,
    RunProcess,
    Git,
    Network,
    DeleteOutsideWorkspace,
    Privileged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Allow,
    RequireApproval,
    Deny,
}

#[derive(Debug, Clone)]
pub struct PolicyEngine {
    profile: PermissionProfile,
}

impl PolicyEngine {
    pub fn new(profile: PermissionProfile) -> Self {
        Self { profile }
    }

    pub fn profile(&self) -> PermissionProfile {
        self.profile
    }

    /// Risk-based decision (§9.2).
    pub fn decide(&self, capability: Capability, risk: RiskLevel) -> Decision {
        use Capability::*;
        use Decision::*;
        use PermissionProfile::*;

        // Never silently allowed under any profile.
        if matches!(capability, Privileged | DeleteOutsideWorkspace) {
            return RequireApproval;
        }

        match self.profile {
            Trusted => Allow,
            Supervised => match (capability, risk) {
                (_, RiskLevel::High) => RequireApproval,
                (WriteFile, RiskLevel::Medium) => RequireApproval,
                (Network, _) => RequireApproval,
                _ => Allow,
            },
            Isolated => match (capability, risk) {
                (_, RiskLevel::High) => RequireApproval,
                _ => Allow,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privileged_and_outside_delete_always_require_approval() {
        for profile in [
            PermissionProfile::Trusted,
            PermissionProfile::Supervised,
            PermissionProfile::Isolated,
        ] {
            let policy = PolicyEngine::new(profile);
            for capability in [Capability::Privileged, Capability::DeleteOutsideWorkspace] {
                assert_eq!(
                    policy.decide(capability, RiskLevel::Low),
                    Decision::RequireApproval
                );
            }
        }
    }

    #[test]
    fn supervised_gates_high_risk_writes_and_network() {
        let policy = PolicyEngine::new(PermissionProfile::Supervised);
        assert_eq!(
            policy.decide(Capability::RunProcess, RiskLevel::High),
            Decision::RequireApproval
        );
        assert_eq!(
            policy.decide(Capability::WriteFile, RiskLevel::Medium),
            Decision::RequireApproval
        );
        assert_eq!(
            policy.decide(Capability::Network, RiskLevel::Low),
            Decision::RequireApproval
        );
        assert_eq!(
            policy.decide(Capability::ReadFile, RiskLevel::Low),
            Decision::Allow
        );
        assert_eq!(
            policy.decide(Capability::RunProcess, RiskLevel::Medium),
            Decision::Allow
        );
    }

    #[test]
    fn trusted_allows_isolated_blocks_high_risk() {
        let trusted = PolicyEngine::new(PermissionProfile::Trusted);
        assert_eq!(
            trusted.decide(Capability::WriteFile, RiskLevel::High),
            Decision::Allow
        );
        let isolated = PolicyEngine::new(PermissionProfile::Isolated);
        assert_eq!(
            isolated.decide(Capability::RunProcess, RiskLevel::High),
            Decision::RequireApproval
        );
        assert_eq!(
            isolated.decide(Capability::WriteFile, RiskLevel::Medium),
            Decision::Allow
        );
    }
}
