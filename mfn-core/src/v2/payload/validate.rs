use crate::v2::{ContractError, Result, MAX_TOP_K};
use std::collections::BTreeMap;

pub(super) fn collection(length: usize, maximum: usize) -> Result<()> {
    if length > maximum {
        return Err(ContractError::Config("collection limit exceeded"));
    }
    Ok(())
}

pub(super) fn tags(values: &[String]) -> Result<()> {
    collection(values.len(), 128)?;
    for value in values {
        text_bytes(value, 128)?;
    }
    Ok(())
}

pub(super) fn metadata(values: &BTreeMap<String, String>) -> Result<()> {
    collection(values.len(), 128)?;
    for (key, value) in values {
        text_bytes(key, 128)?;
        text_bytes(value, 8192)?;
    }
    Ok(())
}

fn text_bytes(value: &str, maximum: usize) -> Result<()> {
    if value.len() > maximum {
        return Err(ContractError::Config("UTF-8 byte limit exceeded"));
    }
    Ok(())
}

pub fn default_top_k() -> usize {
    10
}

pub(super) fn identifier(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
        return Err(ContractError::Identifier("bounded nonempty identifier"));
    }
    Ok(())
}

pub(super) fn top_k(value: usize) -> Result<()> {
    if value == 0 || value > MAX_TOP_K {
        return Err(ContractError::Config("top_k outside 1..100"));
    }
    Ok(())
}
