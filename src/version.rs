use crate::stable_hash;

pub const PRODUCT: &str = "ParseForest";
pub const CRATE_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PROTOCOL_VERSION: u32 = 1;
pub const SNAPSHOT_VERSION: u32 = 2;
pub const LEGACY_GRAMMAR_VERSION: u32 = 1;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapabilitySet {
    pub product: &'static str,
    pub crate_version: &'static str,
    pub protocol_version: u32,
    pub snapshot_version: u32,
    pub capabilities: Vec<&'static str>,
    pub identity: u64,
}

pub fn capabilities() -> CapabilitySet {
    let capabilities = vec![
        "ambiguous-packed-forest",
        "transactional-utf8-edit",
        "structural-reuse-ledger",
        "grammar-owned-recovery",
        "full-rebuild-reference",
        "digest-trailed-snapshot",
        "legacy-rule-migration",
        "revision-pinned-pagination",
        "diagnostic-lifecycle-ledger",
    ];
    let material = format!(
        "{}:{}:{}:{}:{}",
        PRODUCT,
        CRATE_VERSION,
        PROTOCOL_VERSION,
        SNAPSHOT_VERSION,
        capabilities.join(",")
    );
    CapabilitySet {
        product: PRODUCT,
        crate_version: CRATE_VERSION,
        protocol_version: PROTOCOL_VERSION,
        snapshot_version: SNAPSHOT_VERSION,
        capabilities,
        identity: stable_hash(&[material.as_bytes()]),
    }
}
