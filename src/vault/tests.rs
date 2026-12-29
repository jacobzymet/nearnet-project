use crate::test_util::TestDir;
use crate::vault::crypto::generate_keypair_hex;
use crate::vault::model::*;
use crate::vault::store::Vault;
use std::collections::BTreeMap;

mod acl;
mod actions;
mod cache_control;
mod ingest;
mod integration;
mod privacy;
mod query;
mod revalidation;
mod revocation;
mod vary;

pub(super) fn sample_item(path: &str, cc: &str) -> BundleItem {
    BundleItem {
        path: path.into(),
        content_type: "text/html".into(),
        body_utf8: Some(format!("<h1>{path}</h1><p>Synthetic Reference Document</p>")),
        body_b64: None,
        cache_control: cc.into(),
        vary_headers: vec![],
        vary_values: BTreeMap::new(),
        etag: Some("\"v1\"".into()),
        online_only: false,
        private_principal: None,
        title: format!("Doc {path}"),
        links: vec![],
    }
}

pub(super) fn setup_vault(label: &str) -> (TestDir, Vault, String, String) {
    let dir = TestDir::new(label);
    let (priv_a, pub_a) = generate_keypair_hex().unwrap();
    let mut v = Vault::open(&dir).unwrap();
    v.add_publisher("pub-earth".into(), pub_a.clone(), vec!["earth.test".into()]).unwrap();
    v.set_acl(AclRule {
        origin: "earth.test".into(),
        path_prefix: "/".into(),
        audience: "mars-region".into(),
        reach: true,
        store: true,
        serve: true,
        forward: true,
    })
    .unwrap();
    (dir, v, priv_a, pub_a)
}

fn sign_test_bundle(
    pkcs8_hex: &str,
    origin: &str,
    audience: &str,
    version: u64,
    items: Vec<BundleItem>,
) -> SignedBundle {
    Vault::sign_bundle(
        BundlePayload {
            bundle_id: format!("bundle-{version}"),
            origin: origin.into(),
            publisher_id: "pub-earth".into(),
            version,
            issued_at: 1000,
            expires_at: 2000,
            audience: audience.into(),
            items,
        },
        pkcs8_hex,
    )
    .unwrap()
}

fn mars_query(vault: &Vault, path: &str, now: u64, uncertainty: u64) -> QueryResult {
    vault.query("earth.test", path, "mars-region", now, uncertainty, &BTreeMap::new())
}

fn signed_earth_bundle(
    key: &str,
    id: &str,
    version: u64,
    issued_at: u64,
    expires_at: u64,
    items: Vec<BundleItem>,
) -> SignedBundle {
    Vault::sign_bundle(
        BundlePayload {
            bundle_id: id.into(),
            origin: "earth.test".into(),
            publisher_id: "pub-earth".into(),
            version,
            issued_at,
            expires_at,
            audience: "mars-region".into(),
            items,
        },
        key,
    )
    .unwrap()
}
