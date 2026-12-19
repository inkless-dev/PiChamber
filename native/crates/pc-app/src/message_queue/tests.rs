//! Ports of `messageQueueStore.test.ts` and the dispatch cases of
//! `useQueuedMessageAutoSend.test.ts` that are pure queue logic.

use super::*;
use pc_protocol::model::RetryInfo;

const RT: &str = "runtime-current";
const EPOCH: &str = "epoch-current";

fn ctx() -> SendContext<'static> {
    SendContext {
        runtime_key: RT,
        stream_epoch: Some(EPOCH),
    }
}

fn no_epoch() -> SendContext<'static> {
    SendContext {
        runtime_key: RT,
        stream_epoch: None,
    }
}

fn target(session: &str) -> QueueTarget {
    QueueTarget::new(session, "/repo", RT).unwrap()
}

fn msg(content: &str) -> NewQueuedMessage {
    NewQueuedMessage {
        content: content.into(),
        ..Default::default()
    }
}

fn with_attachment(content: &str, attachment: &str) -> NewQueuedMessage {
    NewQueuedMessage {
        content: content.into(),
        attachments: vec![attachment.into()],
        send_config: None,
    }
}

fn config(provider: &str, model: &str) -> SendConfig {
    SendConfig {
        provider_id: provider.into(),
        model_id: model.into(),
        agent: None,
        variant: None,
    }
}

fn ids(queue: &MessageQueue, target: &QueueTarget) -> Vec<String> {
    queue
        .queue_for(target)
        .iter()
        .map(|m| m.id.clone())
        .collect()
}

// -- store ---------------------------------------------------------------------

#[test]
fn isolates_colliding_session_ids_by_runtime_and_directory() {
    let a = QueueTarget::new("session-1", "/repo", "runtime-a").unwrap();
    let b = QueueTarget::new("session-1", "/repo", "runtime-b").unwrap();
    let c = QueueTarget::new("session-1", "/other", "runtime-a").unwrap();
    let mut q = MessageQueue::new();
    q.add(&a, msg("from A")).unwrap();
    q.add(&b, msg("from B")).unwrap();
    assert_eq!(q.queue_for(&a)[0].content, "from A");
    assert_eq!(q.queue_for(&b)[0].content, "from B");
    assert!(q.queue_for(&c).is_empty());
}

#[test]
fn round_trips_a_composite_queue_key() {
    let t = QueueTarget::new("session-1", "/repo", "runtime-a").unwrap();
    assert_eq!(QueueTarget::parse_key(&t.key()), Some(t));
}

#[test]
fn directory_is_normalised_and_empty_parts_refuse() {
    let t = QueueTarget::new("s", "c:\\Repo\\", "rt").unwrap();
    assert_eq!(t.directory, "C:/Repo");
    assert_eq!(normalize_directory("/"), Some("/".into()));
    assert!(QueueTarget::new("", "/repo", "rt").is_none());
    assert!(QueueTarget::new("s", "  ", "rt").is_none());
    assert!(QueueTarget::new("s", "/repo", "").is_none());
}

#[test]
fn quarantines_legacy_session_only_queues_instead_of_activating_them() {
    let legacy = json!({
        "version": 1,
        "queuedMessages": { "session-1": [{ "id": "queued-1", "content": "legacy", "createdAt": 1 }] },
    });
    let loaded = MessageQueue::from_persisted(&legacy).unwrap();
    assert!(loaded.queue.queues.is_empty());
    assert_eq!(
        loaded.queue.quarantined_legacy()["session-1"][0].content,
        "legacy"
    );
    // Quarantined entries survive a round trip.
    let again = MessageQueue::from_persisted(&loaded.queue.to_persisted()).unwrap();
    assert_eq!(
        again.queue.quarantined_legacy()["session-1"][0].content,
        "legacy"
    );
}

#[test]
fn rejects_the_21st_message_per_target_without_mutating_existing_entries() {
    let t = target("session-1");
    let mut q = MessageQueue::new();
    for i in 0..20 {
        q.add(&t, msg(&format!("message-{i}"))).unwrap();
    }
    let before = q.queue_for(&t).to_vec();
    assert_eq!(q.add(&t, msg("message-20")), Err(QueueFull::Target));
    assert_eq!(q.queue_for(&t), before.as_slice());
    assert_eq!(q.queue_for(&t)[0].content, "message-0");
    assert_eq!(q.queue_for(&t)[19].content, "message-19");
}

#[test]
fn rejects_a_51st_new_target_without_dropping_existing_targets() {
    let mut q = MessageQueue::new();
    for i in 0..50 {
        q.add(
            &target(&format!("session-{i}")),
            msg(&format!("target-{i}")),
        )
        .unwrap();
    }
    assert_eq!(q.targets().count(), 50);
    let extra = target("session-extra");
    assert_eq!(q.add(&extra, msg("extra")), Err(QueueFull::Global));
    assert_eq!(q.targets().count(), 50);
    assert!(q.queue_for(&extra).is_empty());
    // An existing target below its limit still accepts.
    let existing = target("session-0");
    q.add(&existing, msg("more")).unwrap();
    assert_eq!(q.queue_for(&existing).len(), 2);
}

#[test]
fn full_queue_retains_attempts_and_attachments_with_no_change_on_reject() {
    let t = target("session-1");
    let mut q = MessageQueue::new();
    for i in 0..20 {
        let m = if i == 0 {
            with_attachment("m-0", "att-0")
        } else {
            msg(&format!("m-{i}"))
        };
        q.add(&t, m).unwrap();
    }
    let first = q.queue_for(&t)[0].id.clone();
    q.mark_delivery_attempt(&t, &first, SendKind::FollowUp, ctx());
    let snapshot = q.queue_for(&t).to_vec();
    assert!(q.add(&t, msg("overflow")).is_err());
    assert_eq!(q.queue_for(&t), snapshot.as_slice());
    assert_eq!(
        q.queue_for(&t)[0].delivery_attempt,
        Some(DeliveryAttempt {
            kind: SendKind::FollowUp,
            operation_id: first,
            stream_epoch: Some(EPOCH.into()),
        })
    );
    assert_eq!(q.queue_for(&t)[0].attachments, vec!["att-0".to_string()]);
}

#[test]
fn reorder_moves_the_entry_to_the_target_position() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let a = q.add(&t, msg("a")).unwrap();
    let b = q.add(&t, msg("b")).unwrap();
    let c = q.add(&t, msg("c")).unwrap();
    q.reorder(&t, &c, &a);
    assert_eq!(ids(&q, &t), vec![c.clone(), a.clone(), b.clone()]);
    q.reorder(&t, &c, &b);
    assert_eq!(ids(&q, &t), vec![a.clone(), b.clone(), c.clone()]);
    q.reorder(&t, &a, &a);
    q.reorder(&t, &a, "missing");
    assert_eq!(ids(&q, &t), vec![a, b, c]);
}

#[test]
fn pop_to_input_returns_the_entry_and_removes_the_target_when_empty() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, with_attachment("edit me", "att")).unwrap();
    let popped = q.pop_to_input(&t, &id).unwrap();
    assert_eq!(popped.content, "edit me");
    assert_eq!(popped.attachments, vec!["att".to_string()]);
    assert_eq!(q.targets().count(), 0);
    assert!(q.pop_to_input(&t, &id).is_none());
}

// -- claims --------------------------------------------------------------------

#[test]
fn duplicate_claim_for_the_same_id_returns_none_for_the_second_claimant() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    assert_eq!(q.claim(&t, &id, ctx()).unwrap().id, id);
    assert!(q.claim(&t, &id, ctx()).is_none());
    assert!(q.sendable_queue(&t).is_empty());
    assert_eq!(q.queue_for(&t).len(), 1);
}

#[test]
fn candidate_is_the_oldest_and_a_claim_holds_the_queue() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, msg("first")).unwrap();
    q.add(&t, msg("second")).unwrap();
    let first = q.auto_send_candidate(&t, ctx()).unwrap().id.clone();
    assert_eq!(q.queue_for(&t)[0].id, first);
    assert!(q.claim(&t, &first, ctx()).is_some());
    // FIFO hold instead of skipping to the next entry.
    assert!(q.auto_send_candidate(&t, ctx()).is_none());
    assert!(q.claim(&t, &first, ctx()).is_none());
}

#[test]
fn claim_and_candidate_need_the_current_runtime_and_an_epoch() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    assert!(q.claim(&t, &id, no_epoch()).is_none());
    assert!(q.auto_send_candidate(&t, no_epoch()).is_none());
    let other = SendContext {
        runtime_key: "other",
        stream_epoch: Some(EPOCH),
    };
    assert!(q.claim(&t, &id, other).is_none());
    assert!(q.auto_send_candidate(&t, other).is_none());
    assert!(q.sending_ids(&t).is_empty());
}

#[test]
fn completing_only_the_captured_id_preserves_entries_queued_during_awaits() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let first = q.add(&t, msg("first")).unwrap();
    q.claim(&t, &first, ctx()).unwrap();
    q.add(&t, msg("second")).unwrap();
    // Plain removal refuses a claimed id; only completion may remove it.
    assert!(q.remove(&t, &first).is_empty());
    assert_eq!(q.queue_for(&t).len(), 2);
    q.complete(&t, &first);
    assert_eq!(q.queue_for(&t).len(), 1);
    assert_eq!(q.queue_for(&t)[0].content, "second");
    assert!(q.sending_ids(&t).is_empty());
}

#[test]
fn clear_sending_releases_the_claim_so_an_explicit_retry_can_proceed() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    assert!(q.claim(&t, &id, ctx()).is_some());
    assert!(q.claim(&t, &id, ctx()).is_none());
    q.clear_sending(&t, &id);
    assert!(q.claim(&t, &id, ctx()).is_some());
}

#[test]
fn captured_send_config_is_preserved_and_an_absent_variant_stays_absent() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q
        .add(
            &t,
            NewQueuedMessage {
                content: "first".into(),
                attachments: vec![],
                send_config: Some(config("cap-p", "cap-m")),
            },
        )
        .unwrap();
    let claimed = q.claim(&t, &id, ctx()).unwrap();
    let cfg = claimed.send_config.unwrap();
    assert_eq!(
        (cfg.provider_id.as_str(), cfg.model_id.as_str()),
        ("cap-p", "cap-m")
    );
    assert_eq!(cfg.variant, None);
}

#[test]
fn a_claimed_message_is_hidden_from_sendable_but_stays_visible() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let first = q.add(&t, msg("first")).unwrap();
    q.add(&t, msg("second")).unwrap();
    q.mark_sending(&t, &first);
    assert_eq!(q.queue_for(&t).len(), 2);
    let sendable = q.sendable_queue(&t);
    assert_eq!(sendable.len(), 1);
    assert_eq!(sendable[0].content, "second");
    q.clear_sending(&t, &first);
    assert_eq!(q.sendable_queue(&t).len(), 2);
    assert!(q.sending_ids(&t).is_empty());
}

#[test]
fn clear_queue_retains_a_message_whose_send_is_still_awaiting_the_server() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let in_flight = q.add(&t, msg("in flight")).unwrap();
    q.add(&t, msg("merged by composer")).unwrap();
    q.mark_sending(&t, &in_flight);
    q.clear_queue(&t);
    assert_eq!(ids(&q, &t), vec![in_flight]);
}

#[test]
fn clear_queue_drops_everything_once_no_send_is_in_flight() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, msg("queued")).unwrap();
    q.clear_queue(&t);
    assert!(q.queue_for(&t).is_empty());
    assert_eq!(q.targets().count(), 0);
}

// -- delivery attempts -----------------------------------------------------------

#[test]
fn mark_delivery_attempt_persists_kind_and_stable_operation_id_and_blocks_claims() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    q.mark_delivery_attempt(&t, &id, SendKind::FollowUp, ctx());
    let stored = &q.queue_for(&t)[0];
    assert_eq!(
        stored.delivery_attempt,
        Some(DeliveryAttempt {
            kind: SendKind::FollowUp,
            operation_id: id.clone(),
            stream_epoch: Some(EPOCH.into()),
        })
    );
    assert!(!stored.send_failed);
    assert!(q.claim(&t, &id, ctx()).is_none());
    assert!(q.auto_send_candidate(&t, ctx()).is_none());
}

#[test]
fn mark_delivery_attempt_needs_runtime_and_epoch_and_is_idempotent() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    assert!(
        q.mark_delivery_attempt(&t, &id, SendKind::Steer, no_epoch())
            .is_none()
    );
    assert!(q.queue_for(&t)[0].delivery_attempt.is_none());
    let a = q.mark_delivery_attempt(&t, &id, SendKind::Steer, ctx());
    let b = q.mark_delivery_attempt(&t, &id, SendKind::Steer, ctx());
    assert_eq!(a, b);
    assert!(
        q.mark_delivery_attempt(&t, "missing", SendKind::Steer, ctx())
            .is_none()
    );
}

#[test]
fn confirmed_rejection_clears_the_attempt_but_persists_a_fixed_failure_label() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    q.mark_delivery_attempt(&t, &id, SendKind::Steer, ctx());
    q.mark_send_failed(&t, &id);
    let stored = &q.queue_for(&t)[0];
    assert!(stored.delivery_attempt.is_none());
    assert!(stored.send_failed);
    // Nothing but the fixed flag is persisted for a failure.
    let persisted = q.to_persisted().to_string();
    assert!(persisted.contains("\"sendFailed\":true"));
}

#[test]
fn a_send_refused_before_it_ran_drops_the_attempt_without_a_failure_label() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    q.mark_delivery_attempt(&t, &id, SendKind::FollowUp, ctx());
    q.release_refused_send(&t, &id);
    let stored = &q.queue_for(&t)[0];
    assert!(stored.delivery_attempt.is_none());
    assert!(!stored.send_failed);
    assert_eq!(q.auto_send_candidate(&t, ctx()).unwrap().id, id);
}

#[test]
fn unconfirmed_error_retains_the_attempt_for_reload_hold() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    q.mark_delivery_attempt(&t, &id, SendKind::FollowUp, ctx());
    q.mark_send_unconfirmed(&t, &id, SendKind::FollowUp, Some(EPOCH));
    let stored = &q.queue_for(&t)[0];
    assert_eq!(
        stored.delivery_attempt.as_ref().unwrap().kind,
        SendKind::FollowUp
    );
    assert!(!stored.send_failed);
    assert!(q.auto_send_candidate(&t, ctx()).is_none());
}

#[test]
fn unconfirmed_without_a_prior_attempt_creates_one_without_an_epoch() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    q.mark_send_unconfirmed(&t, &id, SendKind::Steer, None);
    assert_eq!(
        q.queue_for(&t)[0].delivery_attempt,
        Some(DeliveryAttempt {
            kind: SendKind::Steer,
            operation_id: id,
            stream_epoch: None,
        })
    );
}

#[test]
fn missing_epoch_attempts_hold_until_an_explicit_new_intent_is_created() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    q.mark_send_unconfirmed(&t, &id, SendKind::FollowUp, None);
    assert!(q.claim(&t, &id, ctx()).is_none());
    assert!(q.auto_send_candidate(&t, ctx()).is_none());
    // Without a current epoch there is no new intent either.
    assert!(q.requeue_with_new_intent(&t, &id, no_epoch()).is_none());

    let new_id = q.requeue_with_new_intent(&t, &id, ctx()).unwrap();
    assert_ne!(new_id, id);
    let requeued = &q.queue_for(&t)[0];
    assert_eq!(requeued.id, new_id);
    assert!(requeued.delivery_attempt.is_none());
    assert_eq!(q.auto_send_candidate(&t, ctx()).unwrap().id, new_id);
}

#[test]
fn requeue_refuses_without_an_attempt_or_while_claimed() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    assert!(q.requeue_with_new_intent(&t, &id, ctx()).is_none());
    q.mark_delivery_attempt(&t, &id, SendKind::FollowUp, ctx());
    q.mark_sending(&t, &id);
    assert!(q.requeue_with_new_intent(&t, &id, ctx()).is_none());
}

#[test]
fn auto_candidate_skips_a_failed_head_but_holds_behind_an_uncertain_head() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let first = q.add(&t, msg("first")).unwrap();
    let second = q.add(&t, msg("second")).unwrap();
    q.mark_send_failed(&t, &first);
    // A failed entity never blocks unrelated later entries.
    assert_eq!(q.auto_send_candidate(&t, ctx()).unwrap().id, second);
    // An explicit steer may still claim the failed entry.
    assert_eq!(q.claim(&t, &first, ctx()).unwrap().id, first);
    q.clear_sending(&t, &first);
    q.mark_delivery_attempt(&t, &first, SendKind::FollowUp, ctx());
    // A new attempt clears the failure label and holds the queue.
    assert!(!q.queue_for(&t)[0].send_failed);
    assert!(q.auto_send_candidate(&t, ctx()).is_none());
}

#[test]
fn pop_and_remove_refuse_a_sending_id_and_completion_removes_it() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, msg("first")).unwrap();
    q.claim(&t, &id, ctx()).unwrap();
    assert!(q.pop_to_input(&t, &id).is_none());
    q.remove(&t, &id);
    assert_eq!(q.queue_for(&t).len(), 1);
    q.complete(&t, &id);
    assert!(q.queue_for(&t).is_empty());
    assert!(q.sending_ids(&t).is_empty());
}

// -- retention and attachment cleanup --------------------------------------------

#[test]
fn clear_queue_retains_sending_and_uncertain_entries_and_never_releases_their_uploads() {
    let t = target("session-clear");
    let mut q = MessageQueue::new();
    q.add(&t, with_attachment("ordinary", "att-ordinary"))
        .unwrap();
    let sending = q
        .add(&t, with_attachment("sending", "att-sending"))
        .unwrap();
    let uncertain = q
        .add(&t, with_attachment("uncertain", "att-uncertain"))
        .unwrap();
    q.claim(&t, &sending, ctx()).unwrap();
    q.mark_delivery_attempt(&t, &uncertain, SendKind::FollowUp, ctx());

    let deletable = q.clear_queue(&t);

    let mut remaining = ids(&q, &t);
    remaining.sort();
    let mut expected = vec![sending, uncertain];
    expected.sort();
    assert_eq!(remaining, expected);
    assert_eq!(deletable, vec!["att-ordinary".to_string()]);
    assert!(q.auto_send_candidate(&t, ctx()).is_none());
}

#[test]
fn clear_all_retains_sending_and_uncertain_across_targets() {
    let a = target("session-a");
    let b = target("session-b");
    let mut q = MessageQueue::new();
    q.add(&a, with_attachment("a-ordinary", "att-a-ordinary"))
        .unwrap();
    let a_uncertain = q
        .add(&a, with_attachment("a-uncertain", "att-a-uncertain"))
        .unwrap();
    let b_sending = q
        .add(&b, with_attachment("b-sending", "att-b-sending"))
        .unwrap();
    q.add(&b, with_attachment("b-ordinary", "att-b-ordinary"))
        .unwrap();
    q.claim(&b, &b_sending, ctx()).unwrap();
    q.mark_delivery_attempt(&a, &a_uncertain, SendKind::Steer, ctx());

    let mut deletable = q.clear_all();
    deletable.sort();

    assert_eq!(ids(&q, &a), vec![a_uncertain]);
    assert_eq!(ids(&q, &b), vec![b_sending.clone()]);
    assert_eq!(
        deletable,
        vec!["att-a-ordinary".to_string(), "att-b-ordinary".to_string()]
    );
    // Retained claims stay so completion can still resolve.
    assert_eq!(q.sending_ids(&b), [b_sending].as_slice());
}

#[test]
fn removing_an_uncertain_entry_drops_display_but_never_releases_its_upload() {
    let t = target("session-remove");
    let mut q = MessageQueue::new();
    let id = q.add(&t, with_attachment("uncertain", "att-u")).unwrap();
    q.mark_delivery_attempt(&t, &id, SendKind::FollowUp, ctx());
    assert!(q.remove(&t, &id).is_empty());
    assert!(q.queue_for(&t).is_empty());
}

#[test]
fn removing_an_ordinary_entry_releases_its_upload() {
    let t = target("session-remove-ordinary");
    let mut q = MessageQueue::new();
    let id = q.add(&t, with_attachment("ordinary", "att-o")).unwrap();
    assert_eq!(q.remove(&t, &id), vec!["att-o".to_string()]);
    assert!(q.queue_for(&t).is_empty());
}

// -- follow-up behaviour -----------------------------------------------------------

#[test]
fn follow_up_behavior_normalisation() {
    use FollowUpBehavior::{Queue, Steer};
    assert_eq!(normalize_follow_up_behavior(Some("immediate"), None), Steer);
    assert_eq!(
        normalize_follow_up_behavior(Some("steer"), Some(true)),
        Steer
    );
    assert_eq!(
        normalize_follow_up_behavior(Some("queue"), Some(false)),
        Queue
    );
    assert_eq!(
        normalize_follow_up_behavior(Some("bogus"), Some(false)),
        Steer
    );
    assert_eq!(normalize_follow_up_behavior(None, Some(true)), Queue);
    assert_eq!(normalize_follow_up_behavior(None, None), Queue);
}

// -- persistence -----------------------------------------------------------------

#[test]
fn persistence_drops_claims_and_keeps_attempts_failures_and_configs() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.set_follow_up_behavior(FollowUpBehavior::Steer);
    let claimed = q
        .add(
            &t,
            NewQueuedMessage {
                content: "claimed".into(),
                attachments: vec!["att".into()],
                send_config: Some(SendConfig {
                    agent: Some("plan".into()),
                    variant: Some("high".into()),
                    ..config("p", "m")
                }),
            },
        )
        .unwrap();
    let failed = q.add(&t, msg("failed")).unwrap();
    let plain = q.add(&t, msg("plain")).unwrap();
    q.claim(&t, &claimed, ctx()).unwrap();
    q.mark_delivery_attempt(&t, &claimed, SendKind::FollowUp, ctx());
    q.mark_send_failed(&t, &failed);

    let value = q.to_persisted();
    let text = serde_json::to_string(&value).unwrap();
    let loaded = MessageQueue::from_persisted(&serde_json::from_str(&text).unwrap()).unwrap();
    assert_eq!(loaded.dropped_entries, 0);
    let restored = loaded.queue;
    assert_eq!(restored.follow_up_behavior(), FollowUpBehavior::Steer);
    // A restart has no in-flight sends: no stale claim strands the entry.
    assert!(restored.sending_ids(&t).is_empty());
    assert_eq!(restored.queue_for(&t), q.queue_for(&t));
    assert_eq!(
        ids(&restored, &t),
        vec![claimed.clone(), failed.clone(), plain]
    );
    // The persisted attempt holds the queue after reload: never resent.
    assert!(restored.auto_send_candidate(&t, ctx()).is_none());
    assert_eq!(
        restored
            .attempt_for_check(&t, &claimed)
            .unwrap()
            .stream_epoch
            .as_deref(),
        Some(EPOCH)
    );
    assert!(restored.queue_for(&t)[1].send_failed);
}

#[test]
fn malformed_persistence_is_a_failure_not_an_empty_queue() {
    assert_eq!(
        MessageQueue::from_persisted(&json!([1, 2])).err(),
        Some(PersistError::Malformed)
    );
    assert_eq!(
        MessageQueue::from_persisted(&json!({ "queuedMessages": {} })).err(),
        Some(PersistError::Malformed)
    );
    assert_eq!(
        MessageQueue::from_persisted(&json!({ "version": 2, "queuedMessages": [] })).err(),
        Some(PersistError::Malformed)
    );
    assert_eq!(
        MessageQueue::from_persisted(&json!({ "version": 9 })).err(),
        Some(PersistError::NewerVersion(9))
    );
}

#[test]
fn one_bad_entry_never_erases_the_rest() {
    let t = target("s");
    let value = json!({
        "version": 2,
        "queuedMessages": {
            t.key(): [
                { "id": "queued-a", "content": "kept", "createdAt": 1 },
                { "content": "no id" },
                { "id": "queued-b", "content": "kept too", "deliveryAttempt": { "kind": "followUp" } },
            ],
            "not a key": [{ "id": "queued-c", "content": "unkeyed" }],
        },
    });
    let loaded = MessageQueue::from_persisted(&value).unwrap();
    assert_eq!(loaded.dropped_entries, 2);
    assert_eq!(ids(&loaded.queue, &t), vec!["queued-a".to_string()]);
    assert_eq!(
        loaded.queue.quarantined_legacy()["not a key"][0].content,
        "unkeyed"
    );
}

// -- auto-send -------------------------------------------------------------------

struct Scan {
    lifecycle: Lifecycle,
    hydrated: bool,
    available: bool,
    now: f64,
    abort_until: Option<f64>,
    fallback: Option<SendConfig>,
    ctx_epoch: Option<&'static str>,
    runtime: &'static str,
}

impl Scan {
    fn ready() -> Self {
        Self {
            lifecycle: Lifecycle::Idle,
            hydrated: true,
            available: true,
            now: 1_000.0,
            abort_until: None,
            fallback: None,
            ctx_epoch: Some(EPOCH),
            runtime: RT,
        }
    }

    fn run(&self, q: &mut MessageQueue, t: &QueueTarget) -> AutoSend {
        let gate = if self.available {
            SessionGate::Row {
                lifecycle: &self.lifecycle,
                hydrated: self.hydrated,
            }
        } else {
            SessionGate::Unavailable
        };
        q.next_auto_send(
            t,
            &AutoSendInput {
                ctx: SendContext {
                    runtime_key: self.runtime,
                    stream_epoch: self.ctx_epoch,
                },
                gate,
                now_ms: self.now,
                abort_hold_until_ms: self.abort_until,
                fallback_config: self.fallback.as_ref(),
            },
        )
    }
}

fn configured(content: &str) -> NewQueuedMessage {
    NewQueuedMessage {
        content: content.into(),
        attachments: vec![],
        send_config: Some(config("p", "m")),
    }
}

fn dispatched(result: AutoSend) -> Dispatch {
    match result {
        AutoSend::Dispatch(d) => *d,
        other => panic!("expected a dispatch, got {other:?}"),
    }
}

#[test]
fn dispatches_once_when_the_session_is_live_idle_and_clears_the_entry_on_accept() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, configured("hello")).unwrap();
    let scan = Scan::ready();

    let d = dispatched(scan.run(&mut q, &t));
    assert_eq!(d.operation_id, id);
    // Wire dispatch: followUp, stable queue id as operation id, queue-time config.
    assert_eq!(d.kind, SendKind::FollowUp);
    assert_eq!(d.origin, Origin::Auto);
    assert_eq!(d.content, "hello");
    assert_eq!(d.stream_epoch, EPOCH);
    assert_eq!(d.config.as_ref().unwrap().model_id, "m");
    // Claimed and attempt recorded before any await.
    assert!(q.is_sending(&t, &id));
    assert_eq!(
        q.queue_for(&t)[0].delivery_attempt.as_ref().unwrap().kind,
        SendKind::FollowUp
    );
    // No second dispatch while it is outstanding.
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::InFlight));

    let done = q.send_finished(&d, QueuedSendResult::Accepted, 1_100.0);
    assert_eq!(done, SendFinished::default());
    assert!(q.queue_for(&t).is_empty());
    assert!(q.sending_ids(&t).is_empty());
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::EmptyQueue));
}

#[test]
fn holds_on_busy_and_retry_then_a_terminal_lifecycle_dispatches() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, configured("hello")).unwrap();
    let mut scan = Scan::ready();

    scan.lifecycle = Lifecycle::BUSY;
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::Busy));
    // A busy row holds even when it is not hydrated.
    scan.hydrated = false;
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::Busy));
    scan.hydrated = true;
    scan.lifecycle = Lifecycle::Busy {
        command: Some("compact".into()),
    };
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::Busy));
    scan.lifecycle = Lifecycle::Retry(RetryInfo::default());
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::Busy));
    assert_eq!(q.queue_for(&t).len(), 1);
    assert!(q.queue_for(&t)[0].delivery_attempt.is_none());

    scan.lifecycle = Lifecycle::Error;
    dispatched(scan.run(&mut q, &t));
}

#[test]
fn unavailable_session_never_dispatches_and_never_demands_hydration() {
    // Disconnected runtime, missing row, colliding directory, archived row.
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, configured("hello")).unwrap();
    let mut scan = Scan::ready();
    scan.available = false;
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::Unavailable));
    assert!(q.queue_for(&t)[0].delivery_attempt.is_none());
    assert!(q.sending_ids(&t).is_empty());
}

#[test]
fn a_cold_idle_row_demands_hydration_once_then_dispatches_from_authoritative_state() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, configured("hello")).unwrap();
    let mut scan = Scan::ready();
    scan.hydrated = false;

    assert_eq!(scan.run(&mut q, &t), AutoSend::DemandHydration);
    // One demand in flight per target.
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::InFlight));
    assert_eq!(
        q.hydration_settled(&t, HydrationOutcome::Hydrated, scan.now),
        None
    );

    scan.hydrated = true;
    dispatched(scan.run(&mut q, &t));
}

#[test]
fn a_transient_hydration_failure_retries_after_bounded_backoff() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, configured("hello")).unwrap();
    let mut scan = Scan::ready();
    scan.hydrated = false;

    assert_eq!(scan.run(&mut q, &t), AutoSend::DemandHydration);
    let wake = q
        .hydration_settled(&t, HydrationOutcome::Failed, 1_000.0)
        .unwrap();
    assert_eq!(wake, 3_000.0);
    // Inside the window: no demand, a wake instead.
    scan.now = 2_000.0;
    assert_eq!(scan.run(&mut q, &t), AutoSend::WakeAt(3_000.0));
    // After it: demand again; a second failure doubles the delay.
    scan.now = 3_000.0;
    assert_eq!(scan.run(&mut q, &t), AutoSend::DemandHydration);
    assert_eq!(
        q.hydration_settled(&t, HydrationOutcome::Failed, 3_000.0),
        Some(7_000.0)
    );
    // Authoritative state clears the backoff.
    scan.now = 7_000.0;
    assert_eq!(scan.run(&mut q, &t), AutoSend::DemandHydration);
    assert_eq!(
        q.hydration_settled(&t, HydrationOutcome::Hydrated, 7_000.0),
        None
    );
    scan.hydrated = true;
    dispatched(scan.run(&mut q, &t));
}

#[test]
fn a_deleted_row_ends_the_demand_without_backoff() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, configured("hello")).unwrap();
    let mut scan = Scan::ready();
    scan.hydrated = false;
    assert_eq!(scan.run(&mut q, &t), AutoSend::DemandHydration);
    assert_eq!(
        q.hydration_settled(&t, HydrationOutcome::RowGone, 1_000.0),
        None
    );
    scan.available = false;
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::Unavailable));
}

#[test]
fn a_stale_runtime_target_never_sends() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, configured("hello")).unwrap();
    let mut scan = Scan::ready();
    scan.runtime = "runtime-new";
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::StaleRuntime));
    assert!(q.queue_for(&t)[0].delivery_attempt.is_none());
}

#[test]
fn without_an_observed_epoch_nothing_dispatches() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, configured("hello")).unwrap();
    let mut scan = Scan::ready();
    scan.ctx_epoch = None;
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::NoCandidate));
    assert!(q.sending_ids(&t).is_empty());
}

#[test]
fn captured_config_is_used_as_is_and_the_fallback_only_serves_legacy_entries() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(
        &t,
        NewQueuedMessage {
            content: "captured".into(),
            attachments: vec![],
            send_config: Some(SendConfig {
                agent: Some("plan".into()),
                ..config("cap-p", "cap-m")
            }),
        },
    )
    .unwrap();
    let mut scan = Scan::ready();
    scan.fallback = Some(SendConfig {
        variant: Some("high".into()),
        ..config("now-p", "now-m")
    });
    let d = dispatched(scan.run(&mut q, &t));
    let cfg = d.config.unwrap();
    // The mutable current selection is never consulted; the absent variant
    // stays absent.
    assert_eq!(
        (cfg.provider_id.as_str(), cfg.model_id.as_str()),
        ("cap-p", "cap-m")
    );
    assert_eq!(cfg.agent.as_deref(), Some("plan"));
    assert_eq!(cfg.variant, None);

    // A legacy entry takes the fallback.
    let legacy = target("legacy");
    q.add(&legacy, msg("legacy")).unwrap();
    let d = dispatched(scan.run(&mut q, &legacy));
    assert_eq!(d.config.unwrap().model_id, "now-m");
}

#[test]
fn a_legacy_entry_without_any_config_releases_its_claim_and_retries() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, msg("legacy")).unwrap();
    let scan = Scan::ready();
    assert_eq!(scan.run(&mut q, &t), AutoSend::WakeAt(3_000.0));
    assert!(q.sending_ids(&t).is_empty());
    assert!(q.queue_for(&t)[0].delivery_attempt.is_none());
}

#[test]
fn the_recent_abort_window_holds_dispatch() {
    assert_eq!(abort_hold_until(10_000.0, 11_000.0), Some(12_000.0));
    assert_eq!(abort_hold_until(10_000.0, 12_000.0), None);
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, configured("hello")).unwrap();
    let mut scan = Scan::ready();
    scan.abort_until = abort_hold_until(10_000.0, 11_000.0);
    assert_eq!(scan.run(&mut q, &t), AutoSend::WakeAt(12_000.0));
    scan.abort_until = None;
    dispatched(scan.run(&mut q, &t));
}

#[test]
fn a_confirmed_failure_persists_a_label_and_later_entries_still_send() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let first = q.add(&t, configured("first")).unwrap();
    let second = q.add(&t, configured("second")).unwrap();
    let scan = Scan::ready();

    let d = dispatched(scan.run(&mut q, &t));
    assert_eq!(d.operation_id, first);
    let done = q.send_finished(&d, QueuedSendResult::Rejected, 1_100.0);
    assert_eq!(done.notice, Some(Notice::Failed));
    assert_eq!(done.wake_at_ms, None);
    assert!(q.queue_for(&t)[0].send_failed);
    assert!(q.queue_for(&t)[0].delivery_attempt.is_none());
    assert!(q.sending_ids(&t).is_empty());

    // No retry loop on the failed head; the unrelated later entry goes.
    let d = dispatched(scan.run(&mut q, &t));
    assert_eq!(d.operation_id, second);
    q.send_finished(&d, QueuedSendResult::Accepted, 1_200.0);
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::NoCandidate));
    assert_eq!(ids(&q, &t), vec![first]);
}

#[test]
fn an_unconfirmed_error_holds_the_queue_and_is_never_auto_resent() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let first = q.add(&t, configured("first")).unwrap();
    q.add(&t, configured("second")).unwrap();
    let scan = Scan::ready();

    let d = dispatched(scan.run(&mut q, &t));
    let done = q.send_finished(&d, QueuedSendResult::Unconfirmed, 1_100.0);
    assert_eq!(done.notice, Some(Notice::Uncertain));
    let stored = &q.queue_for(&t)[0];
    assert_eq!(stored.id, first);
    assert_eq!(
        stored.delivery_attempt.as_ref().unwrap().kind,
        SendKind::FollowUp
    );
    assert!(!stored.send_failed);
    // FIFO hold: the second entry does not jump the uncertain one.
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::NoCandidate));
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::NoCandidate));
}

#[test]
fn a_reloaded_uncertain_attempt_never_resends() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, configured("first")).unwrap();
    let scan = Scan::ready();
    let d = dispatched(scan.run(&mut q, &t));
    // The app dies mid-send: persist and reload.
    let restored = MessageQueue::from_persisted(&q.to_persisted())
        .unwrap()
        .queue;
    let mut restored = restored;
    assert!(restored.sending_ids(&t).is_empty());
    assert_eq!(
        scan.run(&mut restored, &t),
        AutoSend::Hold(Hold::NoCandidate)
    );
    assert_eq!(
        restored.queue_for(&t)[0]
            .delivery_attempt
            .as_ref()
            .unwrap()
            .operation_id,
        d.operation_id
    );
}

#[test]
fn a_refusal_while_the_session_switches_keeps_the_entry_and_sends_it_later() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, configured("first")).unwrap();
    let mut scan = Scan::ready();

    let d = dispatched(scan.run(&mut q, &t));
    let done = q.send_finished(&d, QueuedSendResult::RefusedSwitching, 1_000.0);
    assert_eq!(done.notice, None);
    assert_eq!(done.wake_at_ms, Some(3_000.0));
    let stored = &q.queue_for(&t)[0];
    assert!(stored.delivery_attempt.is_none());
    assert!(!stored.send_failed);

    // Backed off for that message, then sent again unchanged.
    scan.now = 2_000.0;
    assert_eq!(scan.run(&mut q, &t), AutoSend::WakeAt(3_000.0));
    scan.now = 3_000.0;
    let d = dispatched(scan.run(&mut q, &t));
    assert_eq!(d.operation_id, id);
    // A second refusal doubles the delay.
    let done = q.send_finished(&d, QueuedSendResult::RefusedSwitching, 3_000.0);
    assert_eq!(done.wake_at_ms, Some(7_000.0));
    scan.now = 7_000.0;
    let d = dispatched(scan.run(&mut q, &t));
    q.send_finished(&d, QueuedSendResult::Accepted, 7_100.0);
    assert!(q.queue_for(&t).is_empty());
}

#[test]
fn backoff_for_one_message_does_not_hold_a_different_head() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let first = q.add(&t, configured("first")).unwrap();
    let mut scan = Scan::ready();
    let d = dispatched(scan.run(&mut q, &t));
    q.send_finished(&d, QueuedSendResult::RefusedSwitching, 1_000.0);
    // The user edits the head away and a new message arrives.
    q.remove(&t, &first);
    let other = q.add(&t, configured("other")).unwrap();
    scan.now = 1_500.0;
    assert_eq!(dispatched(scan.run(&mut q, &t)).operation_id, other);
}

#[test]
fn a_deleted_session_drops_its_undeliverable_queue() {
    let t = target("gone");
    let other = target("other");
    let mut q = MessageQueue::new();
    q.add(
        &t,
        NewQueuedMessage {
            attachments: vec!["att".into()],
            ..configured("a")
        },
    )
    .unwrap();
    q.add(&other, configured("b")).unwrap();
    let scan = Scan::ready();
    let d = dispatched(scan.run(&mut q, &t));
    let done = q.send_finished(&d, QueuedSendResult::SessionDeleted, 1_000.0);
    // The attempt held the upload, so it is not offered for deletion.
    assert!(done.orphaned_attachments.is_empty());
    assert!(q.queue_for(&t).is_empty());
    // One failed entity never erases another's queue.
    assert_eq!(q.queue_for(&other).len(), 1);
}

#[test]
fn not_sent_releases_the_attempt_with_backoff() {
    let t = target("s");
    let mut q = MessageQueue::new();
    q.add(&t, configured("first")).unwrap();
    let scan = Scan::ready();
    let d = dispatched(scan.run(&mut q, &t));
    let done = q.send_finished(
        &d,
        QueuedSendResult::from(&SendRefused::NotResident),
        1_000.0,
    );
    assert_eq!(done.wake_at_ms, Some(3_000.0));
    assert!(q.queue_for(&t)[0].delivery_attempt.is_none());
    assert!(!q.queue_for(&t)[0].send_failed);
}

#[test]
fn outcome_mapping() {
    assert_eq!(
        QueuedSendResult::from(&SendOutcome::Rejected {
            code: Some(ErrorCode::InvalidPrompt),
            message: "x".into(),
        }),
        QueuedSendResult::Rejected
    );
    assert_eq!(
        QueuedSendResult::from(&SendOutcome::Rejected {
            code: Some(ErrorCode::InvalidSession),
            message: "x".into(),
        }),
        QueuedSendResult::SessionDeleted
    );
    assert_eq!(
        QueuedSendResult::from(&SendOutcome::Unconfirmed { reason: "x".into() }),
        QueuedSendResult::Unconfirmed
    );
    assert_eq!(
        QueuedSendResult::from(&SendRefused::Deleted),
        QueuedSendResult::SessionDeleted
    );
}

#[test]
fn retry_delay_grows_exponentially_and_is_capped() {
    assert_eq!(retry_delay_ms(1), 2_000.0);
    assert_eq!(retry_delay_ms(2), 4_000.0);
    assert_eq!(retry_delay_ms(3), 8_000.0);
    assert_eq!(retry_delay_ms(6), 60_000.0);
    assert_eq!(retry_delay_ms(60), 60_000.0);
    assert_eq!(retry_delay_ms(0), 2_000.0);
}

#[test]
fn scan_targets_serve_only_the_focused_directory_of_the_current_runtime() {
    let mut q = MessageQueue::new();
    let here = target("a");
    let there = QueueTarget::new("b", "/elsewhere", RT).unwrap();
    let foreign = QueueTarget::new("c", "/repo", "other").unwrap();
    q.add(&here, msg("1")).unwrap();
    q.add(&there, msg("2")).unwrap();
    q.add(&foreign, msg("3")).unwrap();
    assert_eq!(q.scan_targets(RT, "/repo/"), vec![here]);
}

// -- send now ----------------------------------------------------------------------

#[test]
fn send_now_claims_steers_and_never_auto_resends_on_uncertainty() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, configured("steer me")).unwrap();

    let d = q.begin_send_now(&t, &id, ctx()).unwrap();
    assert_eq!(d.kind, SendKind::Steer);
    assert_eq!(d.origin, Origin::SendNow);
    assert_eq!(d.operation_id, id);
    assert!(q.is_sending(&t, &id));
    // A racing auto-send or second Send now loses the claim.
    assert_eq!(
        q.begin_send_now(&t, &id, ctx()),
        Err(SendNowRefused::NotClaimable)
    );

    let done = q.send_finished(&d, QueuedSendResult::Unconfirmed, 1_000.0);
    assert_eq!(done.notice, Some(Notice::Uncertain));
    assert_eq!(
        q.queue_for(&t)[0].delivery_attempt.as_ref().unwrap().kind,
        SendKind::Steer
    );
    assert_eq!(
        q.begin_send_now(&t, &id, ctx()),
        Err(SendNowRefused::NotClaimable)
    );
}

#[test]
fn send_now_may_retry_a_failed_entry_and_leaves_an_unrelated_hydration_demand_alone() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, configured("x")).unwrap();
    q.mark_send_failed(&t, &id);
    let mut scan = Scan::ready();
    scan.hydrated = false;
    assert_eq!(scan.run(&mut q, &t), AutoSend::DemandHydration);

    let d = q.begin_send_now(&t, &id, ctx()).unwrap();
    // A send-now rejection gets its own error toast from the caller.
    assert_eq!(
        q.send_finished(&d, QueuedSendResult::Rejected, 1_000.0)
            .notice,
        None
    );
    assert!(q.queue_for(&t)[0].send_failed);
    // The demand's in-flight guard is untouched.
    assert_eq!(scan.run(&mut q, &t), AutoSend::Hold(Hold::InFlight));
}

#[test]
fn send_now_without_an_epoch_holds_the_entry_as_uncertain() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, configured("x")).unwrap();
    // Claim needs an epoch, so without one it is simply not claimable.
    assert_eq!(
        q.begin_send_now(&t, &id, no_epoch()),
        Err(SendNowRefused::NotClaimable)
    );
    assert!(q.queue_for(&t)[0].delivery_attempt.is_none());
}

#[test]
fn apply_receipt_completes_only_on_accepted() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let id = q.add(&t, configured("x")).unwrap();
    q.mark_delivery_attempt(&t, &id, SendKind::FollowUp, ctx());
    assert_eq!(
        q.apply_receipt(&t, &id, ReceiptStatus::Pending),
        ReceiptNotice::Pending
    );
    assert_eq!(
        q.apply_receipt(&t, &id, ReceiptStatus::Unknown),
        ReceiptNotice::Unknown
    );
    assert_eq!(q.queue_for(&t).len(), 1);
    assert_eq!(
        q.apply_receipt(&t, &id, ReceiptStatus::Accepted),
        ReceiptNotice::Completed
    );
    assert!(q.queue_for(&t).is_empty());
    assert!(q.attempt_for_check(&t, &id).is_none());
}

// -- chips -------------------------------------------------------------------------

#[test]
fn chips_reflect_state_and_available_actions() {
    let t = target("s");
    let mut q = MessageQueue::new();
    let normal = q.add(&t, msg("line one\nline two")).unwrap();
    let sending = q.add(&t, msg("sending")).unwrap();
    let failed = q.add(&t, msg("failed")).unwrap();
    let uncertain = q
        .add(
            &t,
            NewQueuedMessage {
                attachments: vec!["a".into(), "b".into()],
                ..msg("u")
            },
        )
        .unwrap();
    let checking = q.add(&t, msg("checking")).unwrap();
    q.claim(&t, &sending, ctx()).unwrap();
    q.mark_send_failed(&t, &failed);
    q.mark_delivery_attempt(&t, &uncertain, SendKind::FollowUp, ctx());
    q.mark_delivery_attempt(&t, &checking, SendKind::FollowUp, ctx());

    let chips = q.chips(&t, std::slice::from_ref(&checking), true);
    let by = |id: &str| chips.iter().find(|c| c.id == id).unwrap();

    assert_eq!(by(&normal).first_line, "line one...");
    assert_eq!(by(&normal).state, ChipState::Normal);
    assert!(by(&normal).can_send_now && by(&normal).can_edit && by(&normal).can_remove);
    assert!(!by(&normal).can_check);

    assert_eq!(by(&sending).state, ChipState::Sending);
    assert!(!by(&sending).can_edit && !by(&sending).can_remove && !by(&sending).can_send_now);

    assert_eq!(by(&failed).state, ChipState::Failed);
    assert_eq!(
        by(&failed).state.label(),
        Some("Send failed. Retry with Steer or remove.")
    );
    assert!(by(&failed).can_send_now);

    assert_eq!(by(&uncertain).state, ChipState::Uncertain);
    assert_eq!(by(&uncertain).attachment_count, 2);
    assert!(by(&uncertain).can_check && !by(&uncertain).can_send_now);

    assert_eq!(by(&checking).state, ChipState::Checking);
    assert!(!by(&checking).can_check && !by(&checking).can_edit);

    // No steering while an extension command runs.
    let no_steer = q.chips(&t, &[], false);
    assert!(no_steer.iter().all(|c| !c.can_send_now));
}

#[test]
fn chip_first_line_is_cut_at_100_characters() {
    assert_eq!(chip_first_line(""), "");
    assert_eq!(chip_first_line("short"), "short");
    let long = "x".repeat(150);
    assert_eq!(chip_first_line(&long), format!("{}...", "x".repeat(100)));
    assert_eq!(
        chip_first_line(&"é".repeat(101)),
        format!("{}...", "é".repeat(100))
    );
}

#[test]
fn notice_text_and_dedupe_id() {
    let t = target("s");
    assert_eq!(Notice::Failed.text(), NOTICE_FAILED);
    assert_eq!(
        Notice::Uncertain.dedupe_id(&t, "queued-1"),
        format!("follow-up-unconfirmed:{}:queued-1", t.key())
    );
}
