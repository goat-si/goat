//! The account half of `viewChanged` (daemon.go:1327-1339) and the wake poke of the entitlement refresh (wake.go:36).

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_proto::mesh::record::Account as Binding;
use goat2_pen_proto::mesh::view::View;

use super::entitlement::{SigninMark, ViewSpan};
use super::tests::{node, signed_in_state};

fn bound(v: &View) -> View {
    let mut b = v.clone();
    b.account = Some(Binding {
        login_url: "https://login.test".into(),
        sub: "sub-1".into(),
        account_id: "acct_1".into(),
        provider: "google".into(),
        ..Binding::default()
    });
    b
}

/// The transition from the published view to a view one publication later, as the view hook sees it when it runs
/// right away: the old view read at the generation before, the new one at the generation after.
fn span_now(a: &super::super::Account) -> ViewSpan {
    let (_, after) = a.published_view();
    a.core.publish_snapshot(); // stands in for the unbinding view's publication (D7a keeps bindings off the core)
    let (_, by) = a.published_view();
    assert_eq!(by, after + 1);
    ViewSpan { after, by }
}

/// A view that loses its binding signs the node out; the hook also pokes the entitlement refresh.
#[tokio::test]
async fn a_lost_binding_signs_out_and_pokes_the_refresh() {
    let n = node(|_, _| {});
    let a = &n.acct;
    a.set_local_account_state_now(Some(signed_in_state("tok-1")));
    let now = a.core.view();
    let pokes = a.local.cell.pokes();
    a.account_view_changed(&bound(&now), &now, span_now(a))
        .await;
    assert!(a.local.cell.with(|i| i.local_acct.is_none()), "signed out");
    assert!(a.is_signed_out_marker());
    assert!(
        a.local.cell.pokes() > pokes,
        "the view change pokes the refresh"
    );

    // A view that keeps (or gains) a binding signs nobody out, and still pokes.
    a.set_local_account_state_now(Some(signed_in_state("tok-2")));
    let pokes = a.local.cell.pokes();
    a.account_view_changed(&now, &bound(&now), span_now(a))
        .await;
    assert!(a.local.cell.with(|i| i.local_acct.is_some()));
    assert!(a.local.cell.pokes() > pokes);
}

/// The account state loaded at start is older than every view: an unbinding signs it out.
#[tokio::test]
async fn the_loaded_sign_in_is_older_than_every_view() {
    let n = node(|_, _| {});
    let a = &n.acct;
    a.local
        .cell
        .with(|i| i.local_acct = Some(signed_in_state("tok-1")));
    assert_eq!(a.signin_mark(), SigninMark::default());
    let now = a.core.view();
    a.account_view_changed(&bound(&now), &now, span_now(a))
        .await;
    assert!(a.local.cell.with(|i| i.local_acct.is_none()));
}

/// Delayed delivery: the unbinding view is published, a sign-in completes, and only then does the hook handle that
/// view. Each kind of sign-in survives; a sign-in applied before the publication does not (the plain case).
#[tokio::test]
async fn a_sign_in_after_the_unbinding_publication_survives_a_late_hook() {
    let n = node(|_, _| {});
    let a = &n.acct;
    let now = a.core.view();
    let sign_ins: [fn(&super::super::Account); 3] = [
        |a| a.set_local_account_state_now(Some(signed_in_state("tok-1"))),
        |a| a.set_entitlement_token("tok-3"),
        |a| a.sync_local_account_from_binding(bound(&a.core.view()).account.as_ref()),
    ];
    for sign_in in sign_ins {
        a.set_local_account_state_now(Some(signed_in_state("tok-0")));
        let span = span_now(a); // the unbinding view is published at span.by ...
        sign_in(a); // ... a sign-in completes ...
        assert_eq!(a.signin_mark().generation, span.by);
        a.account_view_changed(&bound(&now), &now, span).await; // ... and the hook runs late
        assert!(
            a.local.cell.with(|i| i.local_acct.is_some()),
            "the later sign-in stays"
        );
        assert!(!a.is_signed_out_marker());
    }

    // The plain case: the sign-in came first, then the unbinding view; the late hook signs it out.
    a.set_local_account_state_now(Some(signed_in_state("tok-4")));
    let span = span_now(a);
    a.core.publish_snapshot(); // later publications do not move the unbinding's place
    a.account_view_changed(&bound(&now), &now, span).await;
    assert!(a.local.cell.with(|i| i.local_acct.is_none()), "signed out");

    // A hook that runs only after later publications (its old view read at `after`, the new one well after the
    // unbinding) still signs out a sign-in from before `after`.
    a.set_local_account_state_now(Some(signed_in_state("tok-5")));
    let (_, after) = a.published_view();
    for _ in 0..3 {
        a.core.publish_snapshot();
    }
    let (_, by) = a.published_view();
    a.account_view_changed(&bound(&now), &now, ViewSpan { after, by })
        .await;
    assert!(a.local.cell.with(|i| i.local_acct.is_none()));
}

/// Every case of [`ViewSpan::unbinding_follows`]: the unbinding view was published in `(after, by]`, and every view
/// before it in that window was still bound.
#[test]
fn which_sign_ins_an_unbinding_follows() {
    let span = ViewSpan { after: 10, by: 14 };
    let mark = |generation, bound| SigninMark { generation, bound };
    // At or before `after`: the old, bound view was the newest; the unbinding came later.
    for g in [0, 9, 10] {
        assert!(span.unbinding_follows(mark(g, true)), "{g} bound");
        assert!(span.unbinding_follows(mark(g, false)), "{g} unbound");
    }
    // Between: a sign-in that saw a bound view precedes the unbinding; one that saw it unbound follows it.
    for g in [11, 13] {
        assert!(span.unbinding_follows(mark(g, true)), "{g} bound");
        assert!(!span.unbinding_follows(mark(g, false)), "{g} unbound");
    }
    // At or after `by`: the new view was already published.
    for g in [14, 20] {
        assert!(!span.unbinding_follows(mark(g, true)), "{g} bound");
        assert!(!span.unbinding_follows(mark(g, false)), "{g} unbound");
    }
}

/// Links' wake from sleep pokes the refresh, so a node with nothing to refresh before the sleep does not wait for a
/// poke that never comes.
#[tokio::test]
async fn a_wake_from_sleep_pokes_the_refresh() {
    let n = node(|_, _| {});
    let (tx, rx) = tokio::sync::watch::channel(0_u64);
    let task = tokio::spawn(super::entitlement::poke_on_wakes(
        Arc::clone(&n.acct),
        Some(rx),
        n.acct.core.bus().stop_signal(),
    ));
    let pokes = n.acct.local.cell.pokes();
    tx.send_modify(|w| *w += 1);
    tokio::time::timeout(Duration::from_secs(10), async {
        while n.acct.local.cell.pokes() == pokes {
            // discipline-allow: test-fixed-sleep bounded poll of the poke count (the outer timeout), never a sleep then read
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the wake pokes the refresh");
    drop(tx);
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("the forwarder ends with its wakes")
        .unwrap();
}
