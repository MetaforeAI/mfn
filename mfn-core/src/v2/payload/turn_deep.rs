//! Optional additive `turn.recall` secondary context-vector tail recall (`deep`).
use super::validate::identifier;
use crate::v2::{ContractError, Result};
use serde::{Deserialize, Serialize};

/// Bounds and defaults for optional additive `turn.recall` deep context tail recall.
pub const MAX_DEEP_LIMIT: usize = 16;
pub const DEFAULT_DEEP_LIMIT: usize = 5;
pub const DEFAULT_DEEP_MIN_SEMANTIC: f64 = 0.48;

/// Optional additive deep context-vector tail recall routed to `internal.memory.nearest_context`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecallDeep {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default = "default_deep_limit")]
    pub limit: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_semantic: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_min_semantic: Option<f64>,
    #[serde(default)]
    pub delta_lambda: f64,
}

impl RecallDeep {
    /// Validate `space_id`, `limit`, `min_semantic`, `fallback_min_semantic`, and `delta_lambda`.
    ///
    /// # Errors
    /// Returns the first violated rule.
    pub fn validate(&self) -> Result<()> {
        if let Some(space_id) = &self.space_id {
            identifier(space_id)?;
        }
        let ok = self.limit <= MAX_DEEP_LIMIT
            && self
                .min_semantic
                .is_none_or(|floor| floor.is_finite() && floor.abs() <= 1.0)
            && self
                .fallback_min_semantic
                .is_none_or(|floor| floor.is_finite() && floor.abs() <= 1.0)
            && self.delta_lambda.is_finite()
            && (0.0..=1.0).contains(&self.delta_lambda);
        if !ok {
            return Err(ContractError::Config("deep parameters out of range"));
        }
        Ok(())
    }
}

fn default_deep_limit() -> usize {
    DEFAULT_DEEP_LIMIT
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_DEEP_LIMIT, DEFAULT_DEEP_MIN_SEMANTIC, MAX_DEEP_LIMIT};
    use crate::v2::payload::TurnRecall;
    use serde_json::{json, Value};

    fn parse(deep: Value) -> serde_json::Result<TurnRecall> {
        let body = json!({
            "query": {"text": "q"},
            "session": {"kind": "chat", "id": "s1"},
            "deep": deep,
        });
        serde_json::from_value(body)
    }

    #[test]
    fn deep_defaults_and_omission_when_none() {
        let minimal: TurnRecall = serde_json::from_value(json!({
            "query": {"text": "q"},
            "session": {"kind": "chat", "id": "s1"},
        }))
        .unwrap();
        assert!(minimal.deep.is_none());
        assert!(serde_json::to_value(&minimal)
            .unwrap()
            .get("deep")
            .is_none());

        let req = parse(json!({})).unwrap();
        req.validate().unwrap();
        let deep = req.deep.as_ref().unwrap();
        assert_eq!(deep.limit, DEFAULT_DEEP_LIMIT);
        assert_eq!(deep.limit, 5);
        assert_eq!(deep.space_id, None);
        assert_eq!(deep.min_semantic, None);
        assert_eq!(deep.fallback_min_semantic, None);
        assert!((deep.delta_lambda - 0.0).abs() < f64::EPSILON);
        assert!((DEFAULT_DEEP_MIN_SEMANTIC - 0.48).abs() < f64::EPSILON);

        let wire = serde_json::to_value(&req).unwrap();
        assert!(wire["deep"].get("space_id").is_none());
        assert!(wire["deep"].get("min_semantic").is_none());
        assert!(wire["deep"].get("fallback_min_semantic").is_none());

        let explicit_null = parse(json!({"fallback_min_semantic": null})).unwrap();
        explicit_null.validate().unwrap();
        assert_eq!(explicit_null.deep.unwrap().fallback_min_semantic, None);
    }

    #[test]
    fn deep_accepts_boundary_values_and_rejects_invalid_inputs() {
        let ok = |v| parse(v).unwrap().validate().is_ok();
        assert!(ok(json!({
            "limit": 0, "delta_lambda": 0.0, "min_semantic": -1.0, "fallback_min_semantic": -1.0
        })));
        assert!(ok(json!({
            "space_id": "x".repeat(128),
            "limit": MAX_DEEP_LIMIT,
            "delta_lambda": 1.0,
            "min_semantic": 1.0,
            "fallback_min_semantic": 1.0,
        })));
        assert!(ok(json!({"fallback_min_semantic": 0.58})));
        for bad in [
            json!({"limit": MAX_DEEP_LIMIT + 1}),
            json!({"min_semantic": -1.01}),
            json!({"min_semantic": 1.01}),
            json!({"fallback_min_semantic": -1.01}),
            json!({"fallback_min_semantic": 1.01}),
            json!({"fallback_min_semantic": 1.5}),
            json!({"delta_lambda": -0.01}),
            json!({"delta_lambda": 1.01}),
            json!({"space_id": ""}),
            json!({"space_id": "a\nb"}),
            json!({"space_id": "x".repeat(129)}),
        ] {
            assert!(!ok(bad.clone()), "expected invalid: {bad}");
        }
        assert!(parse(json!({"extra": 1})).is_err());

        for non_finite in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut req = parse(json!({})).unwrap();
            req.deep.as_mut().unwrap().min_semantic = Some(non_finite);
            assert!(req.validate().is_err());
            req.deep.as_mut().unwrap().min_semantic = None;
            req.deep.as_mut().unwrap().fallback_min_semantic = Some(non_finite);
            assert!(req.validate().is_err());
            req.deep.as_mut().unwrap().fallback_min_semantic = None;
            req.deep.as_mut().unwrap().delta_lambda = non_finite;
            assert!(req.validate().is_err());
        }
    }
}
