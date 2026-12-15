use serde::{Deserialize, Serialize};

use super::{ContractError, Result, MAX_VECTOR_DIMENSION};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorMode {
    Caller,
}

/// A pool must not compare embeddings produced in different spaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VectorSpace {
    pub id: String,
    pub dimensions: usize,
    pub mode: VectorMode,
}

impl VectorSpace {
    pub fn validate(&self) -> Result<()> {
        if self.id.is_empty() || self.id.len() > 128 || self.id.chars().any(char::is_control) {
            return Err(ContractError::Vector("space ID"));
        }
        validate_dimensions(self.dimensions)
    }

    pub fn validate_vector(&self, space_id: &str, values: &[f32]) -> Result<()> {
        self.validate()?;
        if space_id != self.id {
            return Err(ContractError::Vector("space mismatch"));
        }
        if values.len() != self.dimensions {
            return Err(ContractError::Vector("dimension mismatch"));
        }
        norm(values).map(|_| ())
    }
}

fn validate_dimensions(dimensions: usize) -> Result<()> {
    if dimensions == 0 || dimensions > MAX_VECTOR_DIMENSION {
        return Err(ContractError::Vector("dimension outside 1..8192"));
    }
    Ok(())
}

fn norm(values: &[f32]) -> Result<f64> {
    if values.iter().any(|value| !value.is_finite()) {
        return Err(ContractError::Vector("non-finite value"));
    }
    let squared = values
        .iter()
        .map(|value| f64::from(*value).powi(2))
        .sum::<f64>();
    if squared <= 0.0 || !squared.is_finite() {
        return Err(ContractError::Vector("zero or invalid norm"));
    }
    Ok(squared.sqrt())
}
