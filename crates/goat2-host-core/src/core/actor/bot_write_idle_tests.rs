//! Regression tests for #6828: no-op `Msg::IdleCheck` ticks on a bot conversation must not
//! reserve a Hub write (or fail when Hub admission is frozen), while a stranded queue head or
//! deferred bot switch still reserves a Hub write before mutating.
use super::bot_write::Writes;
use super::*;
use crate::core::test_hosts::make_host_with;
use crate::engine::fake::FakeScript;

#[tokio::test]
async fn noop_idle_check_does_not_reserve_bot_write() {
    let (host, dir, _) = make_host_with(|_| {}, FakeScript::default()).await;
    let thread = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let (tx, _rx) = mpsc::unbounded_channel();
    let (mut actor, _) =
        super::spawn::new_actor(host.clone(), host.store().card(&thread).unwrap(), tx);

    // Freeze bot admission so any call to `begin_bot_write()` fails immediately.
    host.bot_admission().freeze(dir.path()).unwrap();
    let mut writes = Writes::default();

    for tick in 0..5 {
        let gen_ = actor.idle_gen;
        let entered = writes
            .enter(&mut actor, Msg::IdleCheck(gen_), false)
            .await
            .unwrap_or_else(|| {
                panic!("no-op IdleCheck tick {tick} unexpectedly attempted begin_bot_write()")
            });
        writes.leave(&actor, entered.1).await;
    }

    // Stale generation IdleCheck must also stay read-only.
    let stale = actor.idle_gen.wrapping_add(99);
    let entered = writes
        .enter(&mut actor, Msg::IdleCheck(stale), false)
        .await
        .expect("stale IdleCheck must not attempt begin_bot_write()");
    writes.leave(&actor, entered.1).await;

    // Adding a stranded queued input must still require a Hub write (and be refused while frozen).
    let input = goat2_contracts::InputAccepted {
        input_id: InputId::new("stranded-6828"),
        from: InputSource::User,
        mode: InputMode::Followup,
        text: "hello".into(),
        attachments: vec![],
        context_records: vec![],
        client_request_id: "stranded-6828".into(),
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        kind: None,
        source: None,
        request_hash: None,
        starts_run: false,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    host.append(&thread, vec![LogEvent::InputAccepted(input)])
        .unwrap();
    let gen_ = actor.idle_gen;
    assert!(
        writes
            .enter(&mut actor, Msg::IdleCheck(gen_), false)
            .await
            .is_none(),
        "stranded queued input must still go through begin_bot_write()"
    );

    host.bot_admission().thaw(dir.path()).unwrap();
    drop(actor);
    host.shutdown().await;
}
