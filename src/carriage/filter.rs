//! Public-only bundle filtering and ACL checks shared by carriage publish and ingest paths.

use std::collections::BTreeSet;

use crate::carriage::node::CarriageMetrics;
use crate::vault::error::{VaultError, VaultErrorKind};
use crate::vault::model::{AclOp, BundleItem, SignedBundle};
use crate::vault::policy::parse_cc_directive_names;
use crate::vault::store::Vault;

fn parse_cc_directives(cc: &str) -> Result<BTreeSet<String>, &'static str> {
    parse_cc_directive_names(cc)
}

/// Every item in a carried SignedBundle must be explicitly public/shareable.
pub(crate) fn check_bundle_public_carriable(bundle: &SignedBundle) -> Result<(), String> {
    let p = &bundle.payload;
    if p.items.is_empty() {
        return Err("bundle has no items".into());
    }
    for item in &p.items {
        check_item_public_carriable(item)?;
    }
    Ok(())
}

pub(crate) fn check_item_public_carriable(item: &BundleItem) -> Result<(), String> {
    let cc = parse_cc_directives(&item.cache_control)
        .map_err(|_| format!("item {} has invalid cache-control", item.path))?;
    if cc.contains("no-store") {
        return Err(format!("item {} has cache-control no-store", item.path));
    }
    if cc.contains("private") {
        return Err(format!("item {} has cache-control private", item.path));
    }
    if item.private_principal.is_some() {
        return Err(format!("item {} is bound to a private_principal", item.path));
    }
    if item.online_only {
        return Err(format!("item {} is marked online_only", item.path));
    }
    Ok(())
}

pub(crate) fn check_bundle_acl(
    vault: &Vault,
    op: AclOp,
    bundle: &SignedBundle,
) -> Result<(), String> {
    let p = &bundle.payload;
    for item in &p.items {
        if !vault.check_acl(op, &p.origin, &item.path, &p.audience) {
            return Err(format!(
                "acl_{:?}_denied for {}{} (audience={})",
                op, p.origin, item.path, p.audience
            ));
        }
    }
    Ok(())
}

pub(crate) fn classify_vault_error(
    error: &VaultError,
    metrics: &mut CarriageMetrics,
) -> &'static str {
    match error.kind() {
        VaultErrorKind::InvalidSignature
        | VaultErrorKind::UntrustedPublisher
        | VaultErrorKind::UnauthorizedPublisherOrigin => {
            metrics.signature_or_publisher_rejected += 1;
            "signature_or_publisher_rejected"
        }
        VaultErrorKind::ReplayRejected => {
            metrics.stale_replay_rejected += 1;
            "stale_replay_rejected"
        }
        VaultErrorKind::RevokedOnIngest
        | VaultErrorKind::ExpiredOnIngest
        | VaultErrorKind::InvalidGrant => {
            metrics.revoked_or_expired_rejected += 1;
            "revoked_or_expired_rejected"
        }
        _ => {
            metrics.acl_store_denied += 1;
            "vault_ingest_rejected"
        }
    }
}
