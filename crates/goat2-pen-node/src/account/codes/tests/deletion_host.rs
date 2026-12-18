//! Review round 3 (P2): the code-join host takes its invite book's sweep epoch when the request is shown, so an
//! account deletion that runs on the host while both sides answer and confirm refuses the bound invite the host would
//! mint for the joiner (`create_bound`), and the host's mesh does not gain the joiner. Go samples after both
//! confirmations (`codejoin.go:429-444`); this node refuses one more case than Go.

use super::harness::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_deletion_while_both_sides_confirm_refuses_the_bound_invite() {
    let a = scratch("member", &[]);
    let an = start(
        &a,
        Setup {
            sessions: true,
            direct: true,
            ..Setup::default()
        },
    )
    .await;
    let b = scratch("joiner", &["https://relay.example".to_owned()]);
    let bn = start(
        &b,
        Setup {
            no_port: true,
            ..Setup::default()
        },
    )
    .await;
    let mut watch = Client::verified(&an.sock).await;
    watch.send(b"{\"op\":\"join.code.watch\"}\n").await;
    watch.line().await;
    let mut join = Client::verified(&bn.sock).await;
    let addr = an.direct.unwrap();
    join.send(
        format!("{{\"op\":\"join.code\",\"address\":\"{addr}\",\"name\":\"joiner\"}}\n").as_bytes(),
    )
    .await;
    let code = join.json().await;
    assert_eq!(code["t"], "code", "{code}");
    let id = watch.json().await["requests"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // the host's account deletion runs to its end while the request waits for both answers
    let del = call(
        &an.sock,
        b"{\"op\":\"account.delete\",\"confirm\":true,\"confirmPhrase\":\"DELETE ACCOUNT\"}\n",
    )
    .await;
    let del: serde_json::Value = serde_json::from_slice(&del).unwrap();
    assert!(del["steps"].is_array(), "{del}");
    assert!(!an.acct.is_account_deleting());
    join.send(b"{\"op\":\"confirm\"}\n").await;
    let w = watch.json().await;
    assert_eq!(w["requests"][0]["confirmed"], true, "{w}");
    call(
        &an.sock,
        format!("{{\"op\":\"join.code.answer\",\"id\":\"{id}\",\"accept\":true}}\n").as_bytes(),
    )
    .await;
    let end = join.json().await;
    assert!(
        end.get("error").is_some(),
        "the join was not refused: {end}"
    );
    let va = an.core.view();
    assert_eq!(va.members.len(), 1, "the host admitted the joiner");
    assert!(
        !an.m.book().any_live(an.core.now_ms()),
        "the host minted a bound invite after the sweep"
    );
    let vb = bn.core.view();
    assert_eq!(vb.members.len(), 1);
    an.stop().await;
    bn.stop().await;
}
