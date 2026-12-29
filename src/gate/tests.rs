use super::*;
use crate::gate::routes::Hops;

#[test]
fn only_distinct_explicit_chained_alternatives_are_valid() {
    let a = "127.0.0.1:10".parse().unwrap();
    let b = "127.0.0.1:11".parse().unwrap();
    let valid = Hops::Relays(vec![a, b]);
    assert_eq!(valid.candidates(true).unwrap(), &[a, b]);
    assert!(valid.candidates(false).is_err());
    for hops in [vec![], vec![a], vec![a, a], vec![a, b, a]] {
        assert!(Hops::Relays(hops).candidates(true).is_err());
    }
    assert!(serde_json::from_str::<Hops>(r#""example.test:443""#).is_err());
}

#[test]
fn cli_argument_validation_and_help_do_not_panic() {
    let s = |values: &[&str]| -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    };
    assert!(parse_args(&s(&["gate"])).is_err());
    assert!(parse_args(&s(&["gate", "--help"])).unwrap().is_none());
    assert!(parse_args(&s(&["gate", "-h"])).unwrap().is_none());
    assert!(parse_args(&s(&["gate", "predict"])).is_err());
    assert!(parse_args(&s(&["gate", "predict", "x", "1000", "125"])).is_err());
    assert!(parse_args(&s(&["gate", "predict", "1", "2", "3", "4", "5"])).is_err());
    assert!(parse_args(&s(&["gate", "run"])).is_err());
    let command = parse_args(&s(&["gate", "predict", "100", "1000", "125"])).unwrap();
    assert!(matches!(
        command,
        Some(GateCommand::Predict { light_us: 100, rate_bps: 1000, bytes: 125, legs: 6 })
    ));
    assert_eq!(predict_arrival(100, 1000, 125, 6).unwrap(), 1000600);
    assert!(predict_arrival(100, 0, 125, 1).is_err());
}

#[test]
fn route_cache_reloads() {
    use crate::gate::routes::RouteCache;
    use crate::test_util::TestDir;

    let dir = TestDir::new("gate-route-cache");
    std::fs::write(
        dir.path().join("routes"),
        r#"{"earth.test:443":["127.0.0.1:4443",false,1000,1000000]}"#,
    )
    .unwrap();
    let mut cache = RouteCache::default();
    let first = cache.load(dir.path()).unwrap();
    assert!(first.contains_key("earth.test:443"));
    let second = cache.load(dir.path()).unwrap();
    assert_eq!(first, second);

    std::fs::write(dir.path().join("routes"), "{}").unwrap();
    let third = cache.load(dir.path()).unwrap();
    assert!(third.is_empty());
}

#[test]
fn route_parsing_supports_path_budget_and_rejects_zero_rate_or_short_budget() {
    use crate::gate::proxy::{BASE_READ_TIMEOUT, io_timeout_for_route};
    use crate::gate::routes::parse_routes;
    use std::time::Duration;

    let ok_routes = parse_routes(
        br#"{
            "four.test:443": ["127.0.0.1:4443", false, 1000, 1000000],
            "asym.test:443": ["127.0.0.1:4444", true, 1000000, 100000000, 47000000],
            "sym.test:443": ["127.0.0.1:4445", true, 91000000, 100000000, 182000000]
        }"#,
    )
    .unwrap();
    assert_eq!(ok_routes["four.test:443"].effective_path_delay_us(), 1000);
    assert_eq!(
        io_timeout_for_route(
            &ok_routes["four.test:443"],
            BASE_READ_TIMEOUT,
            Duration::from_secs(30)
        ),
        BASE_READ_TIMEOUT
    );
    assert_eq!(ok_routes["asym.test:443"].effective_path_delay_us(), 47_000_000);
    assert_eq!(
        io_timeout_for_route(
            &ok_routes["asym.test:443"],
            BASE_READ_TIMEOUT,
            Duration::from_secs(30)
        ),
        Duration::from_secs(47 * 3 + 30)
    );
    assert_eq!(
        io_timeout_for_route(
            &ok_routes["sym.test:443"],
            BASE_READ_TIMEOUT,
            Duration::from_secs(30)
        ),
        Duration::from_secs(182 * 3 + 30)
    );

    // rate_bps == 0 must be rejected at parse time.
    assert!(parse_routes(br#"{"bad.test:443":["127.0.0.1:4443",false,0,0]}"#).is_err());
    // path_delay_us < local delay_us must be rejected at parse time.
    assert!(
        parse_routes(br#"{"bad.test:443":["127.0.0.1:4443",true,5000,1000000,4000]}"#).is_err()
    );
}

#[test]
fn asymmetric_multihop_chain_succeeds_with_path_budget_and_fails_without() {
    use crate::test_util::TestDir;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    // Simple single-request echo origin.
    let echo_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let echo_addr = echo_listener.local_addr().unwrap();
    let echo_thread = thread::spawn(move || {
        for _ in 0..2 {
            if let Ok((mut s, _)) = echo_listener.accept() {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 64];
                if let Ok(n) = s.read(&mut buf) {
                    let _ = s.write_all(&buf[..n]);
                }
            }
        }
    });

    // Downstream Gate B: 180 ms one-way delay (needs >= 360 ms round trip for CONNECT 200).
    let dir_b = TestDir::new("gate-asym-b");
    std::fs::write(
        dir_b.path().join("routes"),
        format!(r#"{{"earth.test:443":["{echo_addr}",false,180000,100000000]}}"#),
    )
    .unwrap();
    let gate_b = Gate::new(false, dir_b.path().to_path_buf(), 8);
    let listener_b = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr_b = listener_b.local_addr().unwrap();
    let gate_b_srv = gate_b.clone();
    let b_thread = thread::spawn(move || {
        for _ in 0..2 {
            if let Ok((s, _)) = listener_b.accept() {
                let g = gate_b_srv.clone();
                thread::spawn(move || {
                    let _ = g.serve(s);
                });
            }
        }
    });

    // Upstream Gate A: local 10 ms delay, scaled-down base_read_timeout=200ms and margin=50ms.
    // Without path_delay_us, A's timeout is max(200ms, 3*10ms+50ms) = 200ms < 360ms (fails).
    // With path_delay_us=190ms, A's timeout is max(200ms, 3*190ms+50ms) = 620ms > 360ms (succeeds).
    let dir_a = TestDir::new("gate-asym-a");
    let mut gate_a = Gate::new(false, dir_a.path().to_path_buf(), 8);
    gate_a.base_read_timeout = Duration::from_millis(200);
    gate_a.base_write_timeout = Duration::from_millis(500);
    gate_a.delay_timeout_margin = Duration::from_millis(50);

    let run_probe = |route_json: String| -> Vec<u8> {
        std::fs::write(dir_a.path().join("routes"), route_json).unwrap();
        let listener_a = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr_a = listener_a.local_addr().unwrap();
        let g = gate_a.clone();
        let srv = thread::spawn(move || {
            let (s, _) = listener_a.accept().unwrap();
            let _ = g.serve(s);
        });
        let mut client = TcpStream::connect(addr_a).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        client
            .write_all(b"CONNECT earth.test:443 HTTP/1.1\r\nHost: earth.test:443\r\n\r\n")
            .unwrap();
        let mut hdr = [0u8; 128];
        let n = client.read(&mut hdr).unwrap_or(0);
        let mut out = hdr[..n].to_vec();
        if out.starts_with(b"HTTP/1.1 200 ") {
            client.write_all(b"PING").unwrap();
            let mut body = [0u8; 16];
            let m = client.read(&mut body).unwrap_or(0);
            out.extend_from_slice(&body[..m]);
        }
        drop(client);
        let _ = srv.join();
        out
    };

    // 1. Without path budget (4-tuple): upstream header read times out before B replies.
    let without_budget =
        run_probe(format!(r#"{{"earth.test:443":["{addr_b}",true,10000,100000000]}}"#));
    assert!(
        !without_budget.starts_with(b"HTTP/1.1 200 "),
        "expected timeout without path budget, got {:?}",
        String::from_utf8_lossy(&without_budget)
    );

    // 2. With full path budget (5-tuple, 190 ms total): CONNECT and echo both succeed.
    let with_budget =
        run_probe(format!(r#"{{"earth.test:443":["{addr_b}",true,10000,100000000,190000]}}"#));
    assert!(
        with_budget.starts_with(b"HTTP/1.1 200 ") && with_budget.ends_with(b"PING"),
        "expected 200 + PING with path budget, got {:?}",
        String::from_utf8_lossy(&with_budget)
    );

    let _ = b_thread.join();
    let _ = echo_thread.join();
}

#[test]
fn header_deadline_stops_slowloris_and_connection_cap_returns_503() {
    use crate::gate::routes::header_with_deadline;
    use crate::test_util::TestDir;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    // 1. Slowloris trickle client sending 1 byte every 35 ms must hit the 120 ms overall deadline.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let trickle = thread::spawn(move || {
        let mut client = TcpStream::connect(addr).unwrap();
        for b in b"CONNECT earth.test:443 HTTP/1.1\r\nHost: earth.test:443\r\n\r\n" {
            if client.write_all(&[*b]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(35));
        }
    });
    let (mut server_stream, _) = listener.accept().unwrap();
    let started = Instant::now();
    let err = header_with_deadline(&mut server_stream, Duration::from_millis(120)).unwrap_err();
    let elapsed = started.elapsed();
    assert!(
        matches!(err.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock),
        "expected timeout, got {err:?}"
    );
    assert!(elapsed < Duration::from_secs(1), "overall deadline took too long: {elapsed:?}");
    drop(server_stream);
    let _ = trickle.join();

    // 2. Connection concurrency cap rejects excess connections immediately with 503.
    let dir = TestDir::new("gate-cap");
    std::fs::write(dir.path().join("routes"), "{}").unwrap();
    let gate = Gate::new(false, dir.path().to_path_buf(), 1);
    let held_permit = gate.try_acquire_connection().expect("first permit must succeed");
    assert!(gate.try_acquire_connection().is_none(), "second permit must be denied at cap");

    let cap_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let cap_addr = cap_listener.local_addr().unwrap();
    let mut client = TcpStream::connect(cap_addr).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let (accepted, _) = cap_listener.accept().unwrap();
    accept_connection(&gate, accepted);
    let mut resp = Vec::new();
    let _ = client.read_to_end(&mut resp);
    assert_eq!(resp, b"HTTP/1.1 503 Service Unavailable\r\n\r\n");

    drop(held_permit);
    assert!(gate.try_acquire_connection().is_some(), "permit must be released on drop");
}
