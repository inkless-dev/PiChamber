use crate::store::WriteError;

/// Longest accepted document name.
pub const MAX_NAME_LEN: usize = 64;

const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Names are 1..=64 chars of `[A-Za-z0-9_-]` and not a Windows reserved device
/// name, so they are always a single safe file stem on every platform.
pub fn validate_name(name: &str) -> Result<(), WriteError> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !RESERVED.contains(&name.to_ascii_lowercase().as_str());
    if ok {
        Ok(())
    } else {
        Err(WriteError::InvalidName(name.chars().take(80).collect()))
    }
}
