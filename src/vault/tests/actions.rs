use crate::test_util::TestDir;
use crate::vault::actions::{ActionCreateRequest, ActionTransitionRequest};
use crate::vault::model::*;
use crate::vault::store::Vault;

#[test]
fn action_intent_and_receipt_survive_restart() {
    let dir = TestDir::new("intent");
    let create = |v: &mut Vault, body, rev| {
        v.action_create(ActionCreateRequest {
            action_id: "id".into(),
            origin: "earth.test".into(),
            path: "/api/actions".into(),
            payload: serde_json::json!({"n": body}),
            expected_revision: Some(rev),
            now: 10,
            note: None,
        })
    };
    let mut v = Vault::open(&dir).unwrap();
    create(&mut v, 1, 0).unwrap();
    assert!(create(&mut v, 2, 0).unwrap_err().to_string().contains("idempotency_conflict"));
    assert!(
        v.action_transition(
            "id",
            ActionTransitionRequest {
                next: ActionStatus::InFlight,
                now: 11,
                note: String::new(),
                commit_seq: Some(1),
                committed_revision: None,
                deduplicated: false,
                conflict_reason: None,
            },
        )
        .is_err()
    );
    v.action_transition(
        "id",
        ActionTransitionRequest {
            next: ActionStatus::InFlight,
            now: 11,
            note: String::new(),
            commit_seq: None,
            committed_revision: None,
            deduplicated: false,
            conflict_reason: None,
        },
    )
    .unwrap();
    let confirm = |v: &mut Vault, seq, rev| {
        v.action_transition(
            "id",
            ActionTransitionRequest {
                next: ActionStatus::Confirmed,
                now: 12,
                note: String::new(),
                commit_seq: seq,
                committed_revision: rev,
                deduplicated: false,
                conflict_reason: None,
            },
        )
    };
    assert!(confirm(&mut v, None, None).is_err());
    assert!(confirm(&mut v, Some(0), Some(1)).is_err());
    confirm(&mut v, Some(1), Some(1)).unwrap();
    drop(v);
    let mut v = Vault::open(&dir).unwrap();
    assert!(create(&mut v, 1, 99).is_err());
    assert!(confirm(&mut v, Some(2), Some(1)).is_err());
    assert!(confirm(&mut v, Some(1), Some(2)).is_err());
    let rec = create(&mut v, 1, 0).unwrap();
    assert_eq!(rec.commit_seq, Some(1));
    assert_eq!(rec.history.len(), 3);
}
