use super::*;
use std::io::BufRead;
use std::net::TcpStream;

use rustls::pki_types::ServerName;
use rustls::{ClientConnection, StreamOwned};
use serde_json::Value;

use crate::fed::proto::{EnvelopeKind, Frame, WithdrawItem, now_unix_s, read_frame, write_frame};
use crate::fed::tls::build_client_config;
use crate::fed::{PROTOCOL_VERSION, PUBLIC_EXPORT_CLASS};

use std::process::Command;

use crate::test_util::TestDir;

fn receiver_config(cert: &Path, key: &Path, sender: &Path, imports: Vec<String>) -> NodeConfig {
    let peer = peer_cfg(None, vec![sender.to_string_lossy().into_owned()], imports, vec![]);
    base_node_config("node-b", cert, key, BTreeMap::from([("node-a".into(), peer)]))
}

fn weather_item(now: u64, id: &str, route: &str, seq: u64, payload: &str) -> PublishItem {
    PublishItem {
        version: PROTOCOL_VERSION,
        id: id.into(),
        route: route.into(),
        origin: "node-a".into(),
        seq,
        classification: PUBLIC_EXPORT_CLASS.into(),
        export_grant: true,
        created_at: now,
        expires_at: now + 600,
        hop_limit: 4,
        path: vec!["node-a".into()],
        payload: payload.into(),
    }
}

fn gen_self_signed_cert(dir: &Path, name: &str) -> (PathBuf, PathBuf) {
    let cert = dir.join(format!("{name}.crt"));
    let key = dir.join(format!("{name}.key"));
    let status = Command::new("openssl")
        .args([
            "req",
            "-x509",
            "-newkey",
            "ed25519",
            "-nodes",
            "-subj",
            &format!("/CN={name}"),
            "-days",
            "2",
            "-keyout",
            key.to_str().unwrap(),
            "-out",
            cert.to_str().unwrap(),
        ])
        .output()
        .expect("openssl must be available for mTLS node tests");
    assert!(status.status.success(), "openssl failed: {}", String::from_utf8_lossy(&status.stderr));
    (cert, key)
}

fn write_node_config(dir: &Path, cfg: &NodeConfig) {
    let bytes = serde_json::to_vec_pretty(cfg).unwrap();
    fs::write(dir.join("config.json"), bytes).unwrap();
}

fn base_node_config(
    node_id: &str,
    cert: &Path,
    key: &Path,
    peers: BTreeMap<String, PeerConfig>,
) -> NodeConfig {
    NodeConfig {
        node_id: node_id.into(),
        listen_addr: "127.0.0.1:0".into(),
        ctl_addr: "127.0.0.1:0".into(),
        cert_path: cert.to_string_lossy().into_owned(),
        key_path: key.to_string_lossy().into_owned(),
        max_store_items: 128,
        max_store_bytes: 1_048_576,
        max_seen_entries: 512,
        sync_interval_ms: 50,
        peers,
    }
}

fn peer_cfg(
    addr: Option<String>,
    trust_certs: Vec<String>,
    allow_import_routes: Vec<String>,
    allow_export_routes: Vec<String>,
) -> PeerConfig {
    PeerConfig {
        addr,
        trust_certs,
        allow_import_routes,
        allow_export_routes,
        allow_transit: true,
        max_ttl_s: 86_400,
        max_item_bytes: MAX_PAYLOAD_BYTES,
        max_queue_items: 64,
        max_queue_bytes: 262_144,
        enabled: true,
    }
}

fn start_fed_listener(node: Arc<Node>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    *node.fed_addr.write().unwrap() = addr.clone();
    let handle = thread::spawn(move || {
        while !node.shutdown.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let n = node.clone();
                    thread::spawn(move || n.handle_inbound(stream));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (addr, handle)
}

#[test]
fn control_listener_rejects_non_loopback_and_bounds_input() {
    let dir = TestDir::new("ctl-loopback");
    let (cert, key) = gen_self_signed_cert(&dir, "ctl-node");

    for bad_addr in
        ["0.0.0.0:9000", "[::]:9000", "192.0.2.10:9000", "localhost:9000", "not-an-addr"]
    {
        let mut cfg = base_node_config("ctl-node", &cert, &key, BTreeMap::new());
        cfg.ctl_addr = bad_addr.into();
        write_node_config(&dir, &cfg);
        assert!(load_config(&dir).is_err(), "expected ctl_addr {bad_addr} to be rejected");
    }

    // Valid loopback IPv4 and IPv6 addresses are accepted.
    let mut cfg_v6 = base_node_config("ctl-node", &cert, &key, BTreeMap::new());
    cfg_v6.ctl_addr = "[::1]:0".into();
    write_node_config(&dir, &cfg_v6);
    assert!(load_config(&dir).is_ok());

    let cfg_v4 = base_node_config("ctl-node", &cert, &key, BTreeMap::new());
    write_node_config(&dir, &cfg_v4);
    let node = Node::open(dir.path().to_path_buf()).unwrap();

    // Reload cannot switch ctl_addr to non-loopback or another address.
    let mut bad_reload = cfg_v4.clone();
    bad_reload.ctl_addr = "0.0.0.0:9999".into();
    write_node_config(&dir, &bad_reload);
    assert!(node.reload().is_err());
    assert_eq!(node.config.read().unwrap().ctl_addr, "127.0.0.1:0");

    // Bounded control line reader rejects oversized input without unbounded buffering.
    let huge =
        format!("{{\"cmd\":\"status\",\"pad\":\"{}\"}}\n", "a".repeat(MAX_CTL_LINE_BYTES + 64));
    let err =
        read_bounded_ctl_line(io::Cursor::new(huge.as_bytes()), MAX_CTL_LINE_BYTES).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);

    // Live control socket rejects oversized line cleanly and stays responsive.
    let ctl_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ctl_addr = ctl_listener.local_addr().unwrap();
    let node_srv = node.clone();
    let srv_handle = thread::spawn(move || {
        for _ in 0..2 {
            let (stream, peer) = ctl_listener.accept().unwrap();
            assert!(peer.ip().is_loopback());
            node_srv.handle_ctl_conn(stream);
        }
    });

    {
        // Send exactly MAX_CTL_LINE_BYTES + 1 bytes so bounded reader hits the cap cleanly.
        let over_by_one = "a".repeat(MAX_CTL_LINE_BYTES + 1);
        let mut client = TcpStream::connect(ctl_addr).unwrap();
        client.write_all(over_by_one.as_bytes()).unwrap();
        client.flush().unwrap();
        let _ = client.shutdown(std::net::Shutdown::Write);
        let mut resp = String::new();
        BufReader::new(client).read_line(&mut resp).unwrap();
        let v: Value = serde_json::from_str(&resp).unwrap();
        assert_eq!(v["ok"], Value::Bool(false));
        assert!(v["error"].as_str().unwrap().contains("max_ctl_bytes"));
    }
    {
        let mut client = TcpStream::connect(ctl_addr).unwrap();
        writeln!(client, "{{\"cmd\":\"status\"}}").unwrap();
        client.flush().unwrap();
        let mut resp = String::new();
        BufReader::new(client).read_line(&mut resp).unwrap();
        let v: Value = serde_json::from_str(&resp).unwrap();
        assert_eq!(v["ok"], Value::Bool(true));
    }
    srv_handle.join().unwrap();
}

#[test]
fn reload_conflicting_acl_while_partitioned_blocks_queued_export_and_lookup() {
    let dir_a = TestDir::new("acl-part-a");
    let dir_b = TestDir::new("acl-part-b");
    let (cert_a, key_a) = gen_self_signed_cert(&dir_a, "node-a");
    let (cert_b, key_b) = gen_self_signed_cert(&dir_b, "node-b");

    let cfg_b = receiver_config(
        &cert_b,
        &key_b,
        &cert_a,
        vec!["mars.weather/*".into(), "mars.secret/*".into()],
    );
    write_node_config(&dir_b, &cfg_b);
    let node_b = Node::open(dir_b.path().to_path_buf()).unwrap();
    let (b_fed_addr, b_handle) = start_fed_listener(node_b.clone());

    let mut peers_a = BTreeMap::new();
    peers_a.insert(
        "node-b".into(),
        peer_cfg(
            Some(b_fed_addr.clone()),
            vec![cert_b.to_string_lossy().into_owned()],
            vec![],
            vec!["mars.weather/*".into(), "mars.secret/*".into()],
        ),
    );
    let mut cfg_a = base_node_config("node-a", &cert_a, &key_a, peers_a);
    write_node_config(&dir_a, &cfg_a);
    let node_a = Node::open(dir_a.path().to_path_buf()).unwrap();

    // Partition node-a from node-b and enqueue two exports under initial permissive ACL.
    assert_eq!(
        node_a.handle_ctl_request(json!({"cmd": "partition", "peer_id": "node-b"}))["ok"],
        Value::Bool(true)
    );
    let pub_secret = node_a.handle_ctl_request(json!({
        "cmd": "publish",
        "id": "item-revoked",
        "route": "mars.secret/v1",
        "ttl_s": 600,
        "payload": "classified-after-reload"
    }));
    assert_eq!(pub_secret["ok"], Value::Bool(true));
    let pub_allowed = node_a.handle_ctl_request(json!({
        "cmd": "publish",
        "id": "item-kept",
        "route": "mars.weather/v1",
        "ttl_s": 600,
        "payload": "allowed-after-reload"
    }));
    assert_eq!(pub_allowed["ok"], Value::Bool(true));
    assert_eq!(
        node_a.handle_ctl_request(json!({"cmd": "status"}))["queues"]["node-b"]["items"],
        json!(2)
    );

    // Reload conflicting export ACL on node-a while partitioned: revoke mars.secret/*.
    cfg_a.peers.get_mut("node-b").unwrap().allow_export_routes = vec!["mars.weather/*".into()];
    write_node_config(&dir_a, &cfg_a);
    node_a.reload().unwrap();

    // Heal partition and flush: dequeue must enforce current ACL, dropping item-revoked
    // and delivering only item-kept.
    assert_eq!(
        node_a.handle_ctl_request(json!({"cmd": "heal", "peer_id": "node-b"}))["ok"],
        Value::Bool(true)
    );
    node_a.flush_all_peers();

    assert_eq!(
        node_b.handle_ctl_request(json!({"cmd": "get", "id": "item-revoked"}))["found"],
        Value::Bool(false)
    );
    assert_eq!(
        node_b.handle_ctl_request(json!({"cmd": "get", "id": "item-kept"}))["found"],
        Value::Bool(true)
    );
    let st_a = node_a.handle_ctl_request(json!({"cmd": "status"}));
    assert_eq!(st_a["queues"]["node-b"]["items"], json!(0));
    assert!(st_a["metrics"]["acl_denied"].as_u64().unwrap() >= 1);

    // Lookup authorization check on node-b after import ACL revocation.
    let mut cfg_b_revoked = cfg_b.clone();
    cfg_b_revoked.peers.get_mut("node-a").unwrap().allow_import_routes = vec![];
    write_node_config(&dir_b, &cfg_b_revoked);
    node_b.reload().unwrap();

    let get_revoked = node_b.handle_ctl_request(json!({"cmd": "get", "id": "item-kept"}));
    assert_eq!(get_revoked["found"], Value::Bool(false));
    assert_eq!(get_revoked["status"], json!("unauthorized"));
    assert!(
        node_b.handle_ctl_request(json!({"cmd": "list"}))["items"].as_array().unwrap().is_empty()
    );

    // Restore import ACL but withdraw node-a's credential: lookups must remain denied.
    let mut cfg_b_nocert = cfg_b.clone();
    cfg_b_nocert.peers.get_mut("node-a").unwrap().trust_certs = vec![];
    write_node_config(&dir_b, &cfg_b_nocert);
    node_b.reload().unwrap();

    let get_nocert = node_b.handle_ctl_request(json!({"cmd": "get", "id": "item-kept"}));
    assert_eq!(get_nocert["found"], Value::Bool(false));
    assert_eq!(get_nocert["status"], json!("unauthorized"));
    assert_eq!(get_nocert["reason"], json!("credential_withdrawn"));

    node_b.shutdown.store(true, Ordering::SeqCst);
    b_handle.join().unwrap();
}

#[test]
fn durable_write_failure_blocks_inbound_and_outbound_ack() {
    let dir_a = TestDir::new("dur-fail-a");
    let dir_b = TestDir::new("dur-fail-b");
    let (cert_a, key_a) = gen_self_signed_cert(&dir_a, "node-a");
    let (cert_b, key_b) = gen_self_signed_cert(&dir_b, "node-b");

    let cfg_b = receiver_config(&cert_b, &key_b, &cert_a, vec!["mars.weather/*".into()]);
    write_node_config(&dir_b, &cfg_b);
    let node_b = Node::open(dir_b.path().to_path_buf()).unwrap();

    let now_s = now_unix_s();
    let item = weather_item(now_s, "dur-item-1", "mars.weather/sol1", 1, "durable-check");
    let withdraw = WithdrawItem {
        version: PROTOCOL_VERSION,
        id: "dur-item-1".into(),
        route: "mars.weather/sol1".into(),
        origin: "node-a".into(),
        seq: 2,
        created_at: now_s,
        expires_at: now_s + 600,
        hop_limit: 4,
        path: vec!["node-a".into()],
        reason: "retracted".into(),
    };

    // An unreadable policy snapshot must not consume a replay slot or
    // permanently reject a message on the sender.
    let unavailable = Node::open(dir_b.path().to_path_buf()).unwrap();
    assert!(unavailable.payload_policy.set(Box::new(|_, _, _| Err("busy".into()))).is_ok());
    assert!(matches!(
        unavailable.process_inbound_publish("node-a", item.clone()),
        Frame::Nack { code, .. } if code == "storage_error"
    ));
    assert!(!unavailable.store.lock().unwrap().state.seen_items.contains_key(&item.id));
    // Over-limit history is pruned on insert and cannot substitute for a policy decision.
    {
        let mut store = unavailable.store.lock().unwrap();
        store.max_seen_entries = 1;
        for id in [&item.id[..], "other-expired"] {
            store.state.seen_items.insert(
                id.into(),
                crate::fed::store::SeenRecord {
                    origin: item.origin.clone(),
                    route: item.route.clone(),
                    seq: 0,
                    expires_at: now_s - 1,
                },
            );
        }
    }
    assert!(matches!(unavailable.process_inbound_publish("node-a", item.clone()),
        Frame::Nack { code, .. } if code == "storage_error"));
    assert!(!unavailable.store.lock().unwrap().state.items.contains_key(&item.id));
    drop(unavailable);

    // Sabotage node-b durable save path so atomic write fails.
    let b_sabotage = dir_b.join("state.json.tmp");
    fs::create_dir_all(&b_sabotage).unwrap();

    match node_b.process_inbound_publish("node-a", item.clone()) {
        Frame::Nack { code, .. } => assert_eq!(code, "storage_error"),
        other => {
            panic!("expected Nack(storage_error) on inbound publish save failure, got {other:?}")
        }
    }
    assert!(!node_b.store.lock().unwrap().state.items.contains_key("dur-item-1"));

    match node_b.process_inbound_withdraw("node-a", withdraw) {
        Frame::Nack { code, .. } => assert_eq!(code, "storage_error"),
        other => {
            panic!("expected Nack(storage_error) on inbound withdraw save failure, got {other:?}")
        }
    }
    assert!(!node_b.store.lock().unwrap().state.withdrawals.contains_key("dur-item-1"));

    // Local ctl publish/withdraw and reload also fail closed when durable save fails.
    let ctl_pub = node_b.handle_ctl_request(json!({
        "cmd": "publish",
        "id": "local-fail",
        "route": "mars.weather/local",
        "ttl_s": 600,
        "payload": "x"
    }));
    assert_eq!(ctl_pub["ok"], Value::Bool(false));
    assert!(!node_b.store.lock().unwrap().state.items.contains_key("local-fail"));
    assert!(node_b.reload().is_err());
    assert_eq!(node_b.store.lock().unwrap().state.metrics.reloads, 0);

    // Restore node-b storage and start listener for outbound ACK failure test.
    fs::remove_dir_all(&b_sabotage).unwrap();
    let (b_fed_addr, b_handle) = start_fed_listener(node_b.clone());

    let mut peers_a = BTreeMap::new();
    peers_a.insert(
        "node-b".into(),
        peer_cfg(
            Some(b_fed_addr.clone()),
            vec![cert_b.to_string_lossy().into_owned()],
            vec![],
            vec!["mars.weather/*".into()],
        ),
    );
    let cfg_a = base_node_config("node-a", &cert_a, &key_a, peers_a);
    write_node_config(&dir_a, &cfg_a);
    let node_a = Node::open(dir_a.path().to_path_buf()).unwrap();

    let pub_a = node_a.handle_ctl_request(json!({
        "cmd": "publish",
        "id": "out-ack-fail-1",
        "route": "mars.weather/out1",
        "ttl_s": 600,
        "payload": "hello"
    }));
    assert_eq!(pub_a["ok"], Value::Bool(true));

    // Outgoing snapshot errors must also preserve the queue until recovery.
    let ready = Arc::new(AtomicBool::new(false));
    let available = ready.clone();
    let sender = Arc::downgrade(&node_a);
    assert!(
        node_a
            .payload_policy
            .set(Box::new(move |_, _, _| {
                assert!(sender.upgrade().unwrap().store.try_lock().is_ok());
                available.load(Ordering::SeqCst).then_some(true).ok_or_else(|| "busy".into())
            }))
            .is_ok()
    );
    assert!(node_a.next_authorized_outbound("node-b").is_err());
    ready.store(true, Ordering::SeqCst);
    assert_eq!(node_a.next_authorized_outbound("node-b").unwrap().unwrap().id(), "out-ack-fail-1");

    // Sabotage node-a durable save before outbound delivery so post-ACK queue pop save fails.
    let a_sabotage = dir_a.join("state.json.tmp");
    fs::create_dir_all(&a_sabotage).unwrap();
    let res = node_a.deliver_to_peer("node-b", &b_fed_addr);
    assert!(res.is_err(), "outbound delivery must fail when post-ACK store save fails");
    {
        let st_a = node_a.store.lock().unwrap();
        assert_eq!(st_a.state.metrics.delivered_out, 0);
        assert!(st_a.peek_queue("node-b").is_some());
    }

    node_b.shutdown.store(true, Ordering::SeqCst);
    b_handle.join().unwrap();
}

#[test]
fn stale_item_rejected_after_withdrawal_expiry_on_node() {
    let dir_b = TestDir::new("stale-expiry-b");
    let dir_a = TestDir::new("stale-expiry-a");
    let (cert_a, _key_a) = gen_self_signed_cert(&dir_a, "node-a");
    let (cert_b, key_b) = gen_self_signed_cert(&dir_b, "node-b");

    let cfg_b = receiver_config(&cert_b, &key_b, &cert_a, vec!["mars.weather/*".into()]);
    write_node_config(&dir_b, &cfg_b);
    let node_b = Node::open(dir_b.path().to_path_buf()).unwrap();

    let now_s = now_unix_s();
    let stale_item = weather_item(now_s, "stale-after-wd", "mars.weather/sol9", 1, "old-v1");
    let short_wd = WithdrawItem {
        version: PROTOCOL_VERSION,
        id: "stale-after-wd".into(),
        route: "mars.weather/sol9".into(),
        origin: "node-a".into(),
        seq: 2,
        created_at: now_s,
        expires_at: now_s + 2,
        hop_limit: 4,
        path: vec!["node-a".into()],
        reason: "retracted".into(),
    };

    assert!(matches!(
        node_b.process_inbound_publish("node-a", stale_item.clone()),
        Frame::Ack { kind: EnvelopeKind::Publish, .. }
    ));
    assert!(matches!(
        node_b.process_inbound_withdraw("node-a", short_wd),
        Frame::Ack { kind: EnvelopeKind::Withdraw, .. }
    ));

    // Simulate withdrawal expiry and pruning (tombstone evicted, watermark retained).
    {
        let mut st = node_b.store.lock().unwrap();
        assert_eq!(st.prune_expired(now_s + 5), 1);
        assert!(st.state.withdrawals.is_empty());
        assert_eq!(st.route_withdraw_watermark("node-a", "mars.weather/sol9"), 2);
        st.save().unwrap();
    }

    // Replaying the stale item (or any stale seq <= 2 on the same origin/route) must be rejected.
    match node_b.process_inbound_publish("node-a", stale_item) {
        Frame::Nack { code, .. } => assert_eq!(code, "withdrawn"),
        other => panic!("expected Nack(withdrawn) after withdrawal expiry, got {other:?}"),
    }
    let stale_new_id = weather_item(now_s, "stale-other-id", "mars.weather/sol9", 2, "stale-seq-2");
    match node_b.process_inbound_publish("node-a", stale_new_id) {
        Frame::Nack { code, .. } => assert_eq!(code, "withdrawn"),
        other => panic!("expected Nack(withdrawn) for stale seq <= watermark, got {other:?}"),
    }

    // Fresh item with seq > watermark is accepted.
    let fresh_item = weather_item(now_s, "fresh-after-wd", "mars.weather/sol9", 3, "fresh-v3");
    assert!(matches!(
        node_b.process_inbound_publish("node-a", fresh_item),
        Frame::Ack { kind: EnvelopeKind::Publish, .. }
    ));
    assert_eq!(
        node_b.handle_ctl_request(json!({"cmd": "get", "id": "fresh-after-wd"}))["found"],
        Value::Bool(true)
    );
}

#[test]
fn mid_connection_credential_withdrawal_terminates_inbound_session() {
    let dir_a = TestDir::new("cred-wd-a");
    let dir_b = TestDir::new("cred-wd-b");
    let (cert_a, key_a) = gen_self_signed_cert(&dir_a, "node-a");
    let (cert_b, key_b) = gen_self_signed_cert(&dir_b, "node-b");

    let mut cfg_b = receiver_config(&cert_b, &key_b, &cert_a, vec!["mars.weather/*".into()]);
    write_node_config(&dir_b, &cfg_b);
    let node_b = Node::open(dir_b.path().to_path_buf()).unwrap();
    let (b_fed_addr, b_handle) = start_fed_listener(node_b.clone());

    let mut peers_a = BTreeMap::new();
    peers_a.insert(
        "node-b".into(),
        peer_cfg(
            Some(b_fed_addr.clone()),
            vec![cert_b.to_string_lossy().into_owned()],
            vec![],
            vec!["mars.weather/*".into()],
        ),
    );
    let cfg_a = base_node_config("node-a", &cert_a, &key_a, peers_a);
    write_node_config(&dir_a, &cfg_a);
    let node_a = Node::open(dir_a.path().to_path_buf()).unwrap();

    // Open persistent mTLS session from node-a to node-b.
    let tcp = TcpStream::connect(&b_fed_addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
    let client_cfg =
        build_client_config(node_a.provider.clone(), node_a.tls_state.clone(), "node-b").unwrap();
    let sni = ServerName::try_from("nearnet.peer".to_string()).unwrap();
    let conn = ClientConnection::new(client_cfg, sni).unwrap();
    let mut tls = StreamOwned::new(conn, tcp);
    while tls.conn.is_handshaking() {
        tls.conn.complete_io(&mut tls.sock).unwrap();
    }
    write_frame(&mut tls, &Frame::Hello { version: PROTOCOL_VERSION, node_id: "node-a".into() })
        .unwrap();
    assert!(matches!(read_frame(&mut tls), Ok(Frame::HelloAck { .. })));

    let now_s = now_unix_s();
    let item1 = weather_item(now_s, "sess-1", "mars.weather/s1", 1, "before-revoke");
    write_frame(&mut tls, &Frame::Publish(item1)).unwrap();
    assert!(matches!(read_frame(&mut tls), Ok(Frame::Ack { .. })));

    // Withdraw node-a's cert on node-b while connection remains open.
    cfg_b.peers.get_mut("node-a").unwrap().trust_certs = vec![];
    write_node_config(&dir_b, &cfg_b);
    node_b.reload().unwrap();

    let item2 = weather_item(now_s, "sess-2", "mars.weather/s2", 2, "after-revoke");
    let _ = write_frame(&mut tls, &Frame::Publish(item2));
    match read_frame(&mut tls) {
        Ok(Frame::Error { code, .. }) => assert_eq!(code, "credential_withdrawn"),
        Err(_) => {}
        other => panic!("expected credential_withdrawn error or disconnect, got {other:?}"),
    }
    assert!(!node_b.store.lock().unwrap().state.items.contains_key("sess-2"));

    node_b.shutdown.store(true, Ordering::SeqCst);
    b_handle.join().unwrap();
}

#[test]
fn live_and_virtual_withdrawals_reuse_active_and_expired_publish_sequences() {
    let dir = TestDir::new("withdraw-parity");
    let (cert, key) = gen_self_signed_cert(&dir, "earth");
    write_node_config(&dir, &base_node_config("earth", &cert, &key, BTreeMap::new()));
    let live = Node::open(dir.to_path_buf()).unwrap();
    let mut replay =
        crate::replay::VirtualPeer::open("earth", dir.join("virtual"), BTreeMap::new()).unwrap();
    let route = "mars.weather/sol1";
    let now = now_unix_s();
    for (id, ttl) in [("expired", 60), ("active", 600), ("later", 600)] {
        let item = replay.local_publish(now, id, route, ttl, "data").unwrap();
        let result = live.handle_ctl_request(json!({
            "cmd": "publish", "id": id, "route": route, "expires_at": now + ttl, "payload": "data"
        }));
        assert_eq!(result["seq"], item.seq);
    }
    assert_eq!(live.store.lock().unwrap().prune_expired(now + 60), 1);
    assert_eq!(replay.prune_and_commit(now + 60).unwrap(), 1);
    for (id, seq) in [("expired", 1), ("active", 2)] {
        let result = live.handle_ctl_request(json!({"cmd": "withdraw", "id": id, "route": route}));
        let withdrawal = replay.local_withdraw(now + 60, id, route, "withdrawn", 3600).unwrap();
        assert_eq!(withdrawal.seq, seq);
        assert_eq!(result["seq"], withdrawal.seq);
    }
    assert_eq!(live.store.lock().unwrap().state.next_seq, 3);
    assert_eq!(replay.store.state.next_seq, 3);
}

#[test]
fn ctl_publish_rejects_malformed_types_without_mutating_state() {
    let dir = TestDir::new("ctl-malformed-pub");
    let (cert, key) = gen_self_signed_cert(&dir, "node-a");
    let mut peers = BTreeMap::new();
    peers.insert(
        "node-b".into(),
        peer_cfg(
            Some("127.0.0.1:1".into()),
            vec![cert.to_string_lossy().into_owned()],
            vec![],
            vec!["mars.weather/*".into()],
        ),
    );
    write_node_config(&dir, &base_node_config("node-a", &cert, &key, peers));
    let node = Node::open(dir.to_path_buf()).unwrap();

    for bad_req in [
        json!({"cmd": "publish", "id": "p1", "route": "mars.weather/a", "export_grant": "false", "payload": "hi"}),
        json!({"cmd": "publish", "id": "p2", "route": "mars.weather/a", "classification": 123, "payload": "hi"}),
        json!({"cmd": "publish", "id": "p3", "route": "mars.weather/a", "payload": 999}),
        json!({"cmd": "publish", "id": "p4", "route": "mars.weather/a", "ttl_s": "60", "payload": "hi"}),
        json!({"cmd": "publish", "id": "p5", "route": "mars.weather/a", "export_grant": null, "payload": "hi"}),
        json!({"cmd": "publish", "id": "p6", "route": "mars.weather/a", "unknown_field": true}),
    ] {
        let resp = node.handle_ctl_request(bad_req);
        assert_eq!(resp["ok"], Value::Bool(false), "expected failure for {resp}");
        assert!(resp["error"].as_str().unwrap().contains("invalid publish request"));
    }

    let st = node.store.lock().unwrap();
    assert!(st.state.items.is_empty());
    assert!(st.state.queues.is_empty());
    assert_eq!(st.state.metrics.published_local, 0);
    assert_eq!(st.state.metrics.non_public_blocked, 0);
}

#[test]
fn reload_rejects_changed_listen_addr() {
    let dir = TestDir::new("reload-listen-addr");
    let (cert, key) = gen_self_signed_cert(&dir, "node-a");
    let cfg = base_node_config("node-a", &cert, &key, BTreeMap::new());
    write_node_config(&dir, &cfg);
    let node = Node::open(dir.to_path_buf()).unwrap();

    let mut changed = cfg.clone();
    changed.listen_addr = "127.0.0.1:45555".into();
    write_node_config(&dir, &changed);
    let err = node.reload().unwrap_err();
    assert!(err.to_string().contains("listen_addr"));
    assert_eq!(node.config.read().unwrap().listen_addr, cfg.listen_addr);
}

#[test]
fn ctl_withdraw_reports_skipped_peers_under_queue_pressure() {
    let dir = TestDir::new("ctl-withdraw-full");
    let (cert, key) = gen_self_signed_cert(&dir, "node-a");
    let mut p = peer_cfg(
        Some("127.0.0.1:1".into()),
        vec![cert.to_string_lossy().into_owned()],
        vec![],
        vec!["mars.weather/*".into()],
    );
    p.max_queue_items = 1;
    let peers = BTreeMap::from([("node-b".into(), p)]);
    write_node_config(&dir, &base_node_config("node-a", &cert, &key, peers));
    let node = Node::open(dir.to_path_buf()).unwrap();

    let first = node.handle_ctl_request(json!({
        "cmd": "withdraw", "id": "w1", "route": "mars.weather/a"
    }));
    assert_eq!(first["ok"], true);
    assert_eq!(first["queued_peers"], json!(["node-b"]));
    assert_eq!(first["retry_required"], false);

    // Queue already holds 1 withdrawal, so a second withdrawal cannot evict it.
    let second = node.handle_ctl_request(json!({
        "cmd": "withdraw", "id": "w2", "route": "mars.weather/b"
    }));
    assert_eq!(second["ok"], true);
    assert_eq!(second["queued_peers"], json!([]));
    assert_eq!(second["skipped_peers"]["node-b"], "queue_full_retry_required");
    assert_eq!(second["retry_required"], true);

    // Once queue capacity frees up, retrying the same withdrawal must enqueue instead of
    // failing with duplicate_replay.
    {
        let mut st = node.store.lock().unwrap();
        st.state.queues.clear();
    }
    let retry = node.handle_ctl_request(json!({
        "cmd": "withdraw", "id": "w2", "route": "mars.weather/b"
    }));
    assert_eq!(retry["ok"], true);
    assert_eq!(retry["queued_peers"], json!(["node-b"]));
    assert_eq!(retry["retry_required"], false);
}

#[test]
fn oversized_forwarded_frame_and_legacy_disk_queue_entry_do_not_stall_delivery() {
    use crate::fed::MAX_FRAME_BYTES;

    let dir_a = TestDir::new("fwd-oversize-a");
    let dir_b = TestDir::new("fwd-oversize-b");
    let dir_c = TestDir::new("fwd-oversize-c");
    let (cert_a, _key_a) = gen_self_signed_cert(&dir_a, "node-a");
    // Use a 64-byte node_id for relay B so appending it adds ~67 bytes to JSON path.
    let relay_id = "relay-".to_string() + &"b".repeat(58);
    assert_eq!(relay_id.len(), 64);
    let (cert_b, key_b) = gen_self_signed_cert(&dir_b, &relay_id);
    let (cert_c, key_c) = gen_self_signed_cert(&dir_c, "node-c");

    let cfg_c = base_node_config(
        "node-c",
        &cert_c,
        &key_c,
        BTreeMap::from([(
            relay_id.clone(),
            peer_cfg(
                None,
                vec![cert_b.to_string_lossy().into_owned()],
                vec!["mars.weather/*".into()],
                vec![],
            ),
        )]),
    );
    write_node_config(&dir_c, &cfg_c);
    let node_c = Node::open(dir_c.path().to_path_buf()).unwrap();
    let (c_fed_addr, c_handle) = start_fed_listener(node_c.clone());

    let cfg_b = base_node_config(
        &relay_id,
        &cert_b,
        &key_b,
        BTreeMap::from([
            (
                "node-a".into(),
                peer_cfg(
                    None,
                    vec![cert_a.to_string_lossy().into_owned()],
                    vec!["mars.weather/*".into()],
                    vec![],
                ),
            ),
            (
                "node-c".into(),
                peer_cfg(
                    Some(c_fed_addr.clone()),
                    vec![cert_c.to_string_lossy().into_owned()],
                    vec![],
                    vec!["mars.weather/*".into()],
                ),
            ),
        ]),
    );
    write_node_config(&dir_b, &cfg_b);
    let node_b = Node::open(dir_b.path().to_path_buf()).unwrap();

    // 1. Construct a valid inbound publish whose JSON body is 131,071 bytes (<= MAX_FRAME_BYTES)
    // using JSON-escaped control chars ("\u0001" expands 1 byte -> 6 bytes) within MAX_PAYLOAD_BYTES.
    let now_s = now_unix_s();
    let mut big_item = weather_item(now_s, "big-inbound", "mars.weather/big", 1, "");
    let base_len = Envelope::Publish(big_item.clone()).encoded_body_len().unwrap();
    let target_extra = MAX_FRAME_BYTES - 1 - base_len;
    let ctrl_count = target_extra / 6;
    let rem = target_extra % 6;
    big_item.payload = format!("{}{}", "\x01".repeat(ctrl_count), "a".repeat(rem));
    assert!(big_item.payload.len() <= MAX_PAYLOAD_BYTES);
    let inbound_body_len = Envelope::Publish(big_item.clone()).encoded_body_len().unwrap();
    assert_eq!(inbound_body_len, MAX_FRAME_BYTES - 1);
    assert!(Envelope::Publish(big_item.clone()).fits_frame_limit());
    // Note: encoded_len includes the 4-byte length prefix and exceeds MAX_FRAME_BYTES,
    // verifying the 4-byte prefix is accounted separately from the body cap!
    assert_eq!(Envelope::Publish(big_item.clone()).encoded_len(), MAX_FRAME_BYTES + 3);

    // Relay B accepts big_item locally, sees path-extended body > MAX_FRAME_BYTES, and does NOT
    // poison node-c's outbound queue.
    assert!(matches!(
        node_b.process_inbound_publish("node-a", big_item.clone()),
        Frame::Ack { kind: EnvelopeKind::Publish, .. }
    ));
    assert!(node_b.store.lock().unwrap().peek_queue("node-c").is_none());
    assert!(node_b.store.lock().unwrap().state.metrics.policy_rejected >= 1);

    // A normal item arriving right after flows through to node-c.
    let ok_item = weather_item(now_s, "normal-1", "mars.weather/ok1", 2, "hello");
    assert!(matches!(
        node_b.process_inbound_publish("node-a", ok_item),
        Frame::Ack { kind: EnvelopeKind::Publish, .. }
    ));
    node_b.flush_all_peers();
    assert_eq!(
        node_c.handle_ctl_request(json!({"cmd": "get", "id": "normal-1"}))["found"],
        Value::Bool(true)
    );

    // 2. Simulate a permanently unsendable oversized entry ALREADY on disk ahead of a valid item.
    let mut disk_oversized = big_item;
    disk_oversized.id = "legacy-disk-oversized".into();
    disk_oversized.hop_limit -= 1;
    disk_oversized.path.push(relay_id.clone());
    assert!(!Envelope::Publish(disk_oversized.clone()).fits_frame_limit());
    let mut disk_valid = weather_item(now_s, "after-disk-oversized", "mars.weather/ok2", 3, "ok2");
    disk_valid.hop_limit -= 1;
    disk_valid.path.push(relay_id.clone());
    {
        let mut st = node_b.store.lock().unwrap();
        let q = st.state.queues.entry("node-c".into()).or_default();
        q.entries.push_back(Envelope::Publish(disk_oversized));
        q.entries.push_back(Envelope::Publish(disk_valid));
        q.bytes = q.entries.iter().map(Envelope::encoded_len).sum();
        st.save().unwrap();
    }
    drop(node_b);

    // Reopen B from disk and flush: oversized head is permanently dropped and ok2 delivers.
    let reopened_b = Node::open(dir_b.path().to_path_buf()).unwrap();
    reopened_b.flush_all_peers();
    assert!(reopened_b.store.lock().unwrap().peek_queue("node-c").is_none());
    assert_eq!(
        node_c.handle_ctl_request(json!({"cmd": "get", "id": "after-disk-oversized"}))["found"],
        Value::Bool(true)
    );

    node_c.shutdown.store(true, Ordering::SeqCst);
    c_handle.join().unwrap();
}

#[test]
fn stale_sequence_withdrawal_is_permanent_and_allows_following_item_to_deliver() {
    let dir_a = TestDir::new("stale-seq-a");
    let dir_b = TestDir::new("stale-seq-b");
    let dir_c = TestDir::new("stale-seq-c");
    let (cert_a, _key_a) = gen_self_signed_cert(&dir_a, "node-a");
    let (cert_b, key_b) = gen_self_signed_cert(&dir_b, "node-b");
    let (cert_c, key_c) = gen_self_signed_cert(&dir_c, "node-c");

    let cfg_c = base_node_config(
        "node-c",
        &cert_c,
        &key_c,
        BTreeMap::from([
            (
                "node-a".into(),
                peer_cfg(
                    None,
                    vec![cert_a.to_string_lossy().into_owned()],
                    vec!["mars.weather/*".into()],
                    vec![],
                ),
            ),
            (
                "node-b".into(),
                peer_cfg(
                    None,
                    vec![cert_b.to_string_lossy().into_owned()],
                    vec!["mars.weather/*".into()],
                    vec![],
                ),
            ),
        ]),
    );
    write_node_config(&dir_c, &cfg_c);
    let node_c = Node::open(dir_c.path().to_path_buf()).unwrap();
    let (c_fed_addr, c_handle) = start_fed_listener(node_c.clone());

    let cfg_b = base_node_config(
        "node-b",
        &cert_b,
        &key_b,
        BTreeMap::from([
            (
                "node-a".into(),
                peer_cfg(
                    None,
                    vec![cert_a.to_string_lossy().into_owned()],
                    vec!["mars.weather/*".into()],
                    vec![],
                ),
            ),
            (
                "node-c".into(),
                peer_cfg(
                    Some(c_fed_addr.clone()),
                    vec![cert_c.to_string_lossy().into_owned()],
                    vec![],
                    vec!["mars.weather/*".into()],
                ),
            ),
        ]),
    );
    write_node_config(&dir_b, &cfg_b);
    let node_b = Node::open(dir_b.path().to_path_buf()).unwrap();

    // C already holds doc-1 at seq=5.
    let now_s = now_unix_s();
    let doc1_seq5 = weather_item(now_s, "doc-1", "mars.weather/d1", 5, "newer-v5");
    assert!(matches!(
        node_c.process_inbound_publish("node-a", doc1_seq5),
        Frame::Ack { kind: EnvelopeKind::Publish, .. }
    ));

    // B lacks doc-1, so it accepts and forwards a stale withdrawal seq=1 followed by valid doc-2.
    let stale_wd = WithdrawItem {
        version: PROTOCOL_VERSION,
        id: "doc-1".into(),
        route: "mars.weather/d1".into(),
        origin: "node-a".into(),
        seq: 1,
        created_at: now_s,
        expires_at: now_s + 600,
        hop_limit: 4,
        path: vec!["node-a".into()],
        reason: "old-withdraw".into(),
    };
    assert!(matches!(
        node_b.process_inbound_withdraw("node-a", stale_wd),
        Frame::Ack { kind: EnvelopeKind::Withdraw, .. }
    ));
    let valid_doc2 = weather_item(now_s, "doc-2", "mars.weather/d2", 6, "valid-behind-stale");
    assert!(matches!(
        node_b.process_inbound_publish("node-a", valid_doc2),
        Frame::Ack { kind: EnvelopeKind::Publish, .. }
    ));

    // Flush B -> C: C NACKs stale_sequence, B pops it permanently and delivers doc-2 immediately!
    node_b.flush_all_peers();
    assert!(node_b.store.lock().unwrap().peek_queue("node-c").is_none());
    assert_eq!(node_b.store.lock().unwrap().state.metrics.remote_nacks, 1);
    assert_eq!(
        node_c.handle_ctl_request(json!({"cmd": "get", "id": "doc-2"}))["found"],
        Value::Bool(true)
    );
    assert_eq!(
        node_c.handle_ctl_request(json!({"cmd": "get", "id": "doc-1"}))["found"],
        Value::Bool(true)
    );

    node_c.shutdown.store(true, Ordering::SeqCst);
    c_handle.join().unwrap();
}

#[test]
fn one_slot_relay_withdrawal_queue_retains_second_withdrawal_across_restart_and_reconnect() {
    let dir_a = TestDir::new("wd-slot-a");
    let dir_b = TestDir::new("wd-slot-b");
    let dir_c = TestDir::new("wd-slot-c");
    let (cert_a, _key_a) = gen_self_signed_cert(&dir_a, "node-a");
    let (cert_b, key_b) = gen_self_signed_cert(&dir_b, "node-b");
    let (cert_c, key_c) = gen_self_signed_cert(&dir_c, "node-c");

    let cfg_c = base_node_config(
        "node-c",
        &cert_c,
        &key_c,
        BTreeMap::from([(
            "node-b".into(),
            peer_cfg(
                None,
                vec![cert_b.to_string_lossy().into_owned()],
                vec!["mars.weather/*".into()],
                vec![],
            ),
        )]),
    );
    write_node_config(&dir_c, &cfg_c);
    let node_c = Node::open(dir_c.path().to_path_buf()).unwrap();
    let (c_fed_addr, c_handle) = start_fed_listener(node_c.clone());

    let mut c_peer_cfg = peer_cfg(
        Some(c_fed_addr.clone()),
        vec![cert_c.to_string_lossy().into_owned()],
        vec![],
        vec!["mars.weather/*".into()],
    );
    c_peer_cfg.max_queue_items = 1;
    let mut cfg_b = base_node_config(
        "node-b",
        &cert_b,
        &key_b,
        BTreeMap::from([
            (
                "node-a".into(),
                peer_cfg(
                    None,
                    vec![cert_a.to_string_lossy().into_owned()],
                    vec!["mars.weather/*".into()],
                    vec![],
                ),
            ),
            ("node-c".into(), c_peer_cfg),
        ]),
    );
    cfg_b.max_seen_entries = 2; // Allow w1 + w2, then test backpressure on w3 when full.
    write_node_config(&dir_b, &cfg_b);
    let node_b = Node::open(dir_b.path().to_path_buf()).unwrap();

    // Partition B from C so B's 1-slot queue to C cannot drain yet.
    node_b.handle_ctl_request(json!({"cmd": "partition", "peer_id": "node-c"}));
    let now_s = now_unix_s();
    let mk_wd = |id: &str, route: &str, seq: u64| WithdrawItem {
        version: PROTOCOL_VERSION,
        id: id.into(),
        route: route.into(),
        origin: "node-a".into(),
        seq,
        created_at: now_s,
        expires_at: now_s + 600,
        hop_limit: 4,
        path: vec!["node-a".into()],
        reason: "recalled".into(),
    };

    // First withdrawal occupies the single queue slot; second persists in pending_withdrawals.
    assert!(matches!(
        node_b.process_inbound_withdraw("node-a", mk_wd("w1", "mars.weather/w1", 1)),
        Frame::Ack { kind: EnvelopeKind::Withdraw, .. }
    ));
    assert!(matches!(
        node_b.process_inbound_withdraw("node-a", mk_wd("w2", "mars.weather/w2", 2)),
        Frame::Ack { kind: EnvelopeKind::Withdraw, .. }
    ));
    {
        let st = node_b.store.lock().unwrap();
        assert_eq!(st.state.queues["node-c"].entries.len(), 1);
        assert_eq!(st.state.pending_withdrawals["node-c"].len(), 1);
        assert_eq!(st.state.pending_withdrawals["node-c"][0].id, "w2");
    }

    // Restart B from disk to verify the pending withdrawal obligation survives crash/restart.
    drop(node_b);
    let reopened_b = Node::open(dir_b.path().to_path_buf()).unwrap();
    assert_eq!(reopened_b.store.lock().unwrap().state.pending_withdrawals["node-c"].len(), 1);

    // Reconnect and flush: BOTH w1 and w2 must reach C!
    reopened_b.flush_all_peers();
    {
        let st = reopened_b.store.lock().unwrap();
        assert!(st.peek_queue("node-c").is_none());
        assert!(st.state.pending_withdrawals.is_empty());
    }
    assert_eq!(
        node_c.handle_ctl_request(json!({"cmd": "get", "id": "w1"}))["status"],
        json!("withdrawn")
    );
    assert_eq!(
        node_c.handle_ctl_request(json!({"cmd": "get", "id": "w2"}))["status"],
        json!("withdrawn")
    );

    // Also test bounded backpressure when BOTH the 1-slot peer queue and pending_withdrawals
    // (capped by max_seen_entries) are full: ingress must roll back and return transient store_full.
    reopened_b.handle_ctl_request(json!({"cmd": "partition", "peer_id": "node-c"}));
    {
        let mut st = reopened_b.store.lock().unwrap();
        st.state.withdrawals.clear();
        st.state.route_withdraw_watermarks.clear();
        st.max_seen_entries = 2;
        st.enqueue_for_peer(
            "node-c",
            Envelope::Withdraw(mk_wd("q-fill", "mars.weather/qf", 9)),
            1,
            262_144,
            now_s,
        );
        st.state.pending_withdrawals.insert(
            "node-c".into(),
            std::collections::VecDeque::from([
                mk_wd("p-fill-1", "mars.weather/pf1", 10),
                mk_wd("p-fill-2", "mars.weather/pf2", 11),
            ]),
        );
        st.save().unwrap();
    }
    match reopened_b.process_inbound_withdraw("node-a", mk_wd("w-overflow", "mars.weather/ov", 12))
    {
        Frame::Nack { code, .. } => assert_eq!(code, "store_full"),
        other => {
            panic!("expected transient Nack(store_full) when pending buffer full, got {other:?}")
        }
    }
    assert!(
        !reopened_b.store.lock().unwrap().state.withdrawals.contains_key("w-overflow"),
        "rolled-back withdrawal must not be stored locally on backpressure NACK"
    );

    node_c.shutdown.store(true, Ordering::SeqCst);
    c_handle.join().unwrap();
}
