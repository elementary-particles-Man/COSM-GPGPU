use crate::condition_table::TableEvaluationInput;
use crate::rule_engine::RuleVerdict;
use crate::rule_table::{RuleTableEvaluator, TableRule};
use tuff_core::gpu_contract::GpuExecutionPath;
use tuff_gpgpu::TuffGpgpuBackend;

pub struct VulkanRuleTableBatchEvaluator {
    _backend: TuffGpgpuBackend,
}

impl Default for VulkanRuleTableBatchEvaluator {
    fn default() -> Self {
        Self::new()
    }
}

impl VulkanRuleTableBatchEvaluator {
    pub fn new() -> Self {
        Self {
            _backend: TuffGpgpuBackend::new(Default::default()),
        }
    }

    pub async fn evaluate_batch(
        &self,
        rule: &TableRule,
        inputs: &[TableEvaluationInput],
    ) -> Vec<(String, RuleVerdict, String)> {
        let use_vulkan = inputs.len() > 100;

        if use_vulkan {
            // Attempt Vulkan path
        }

        // Authoritative CPU Fallback
        let evaluator = RuleTableEvaluator::new(rule.clone());
        inputs
            .iter()
            .map(|input| evaluator.evaluate(input))
            .collect()
    }

    pub fn execution_path(&self) -> GpuExecutionPath {
        GpuExecutionPath::CpuFallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule_engine::Severity;

    #[tokio::test]
    async fn test_vulkan_batch_fallback() {
        let evaluator = VulkanRuleTableBatchEvaluator::new();
        let rule = TableRule {
            id: "test".to_string(),
            aliases: vec![],
            severity: Severity::High,
            gate: "TestGate".to_string(),
            surface: vec![],
            default_action: Some(RuleVerdict::Allow),
            conditions: vec![],
            decisions: vec![],
        };

        let inputs = vec![TableEvaluationInput::new()];
        let results = evaluator.evaluate_batch(&rule, &inputs).await;

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].1, RuleVerdict::Allow);
        assert_eq!(evaluator.execution_path(), GpuExecutionPath::CpuFallback);
    }
}
