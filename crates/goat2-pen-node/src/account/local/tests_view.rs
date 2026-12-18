//! The account half of `viewChanged` (daemon.go:1327-1339) and the wake poke of the entitlement refresh (wake.go:36).

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_proto::mesh::record::Account as Binding;
use goat2_pen_proto::mesh::view::View;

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

/// A view that loses its binding signs the node out; the hook also pokes the entitlement refresh.
#[tokio::test]
async fn a_lost_binding_signs_out_and_pokes_the_refresh() {
    let n = node(|_, _| {});
    let a = &n.acct;
    a.set_local_account_state_now(Some(signed_in_state("tok-1")));
    let now = a.core.view();
    let pokes = a.local.cell.pokes();
    let signins = a.signin_generation();
    a.account_view_changed(&bound(&now), &now, signins).await;
    assert!(a.local.cell.with(|i| i.local_acct.is_none()), "signed out");
    assert!(a.is_signed_out_marker());
    assert!(
        a.local.cell.pokes() > pokes,
        "the view change pokes the refresh"
    );

    // A view that keeps (or gains) a binding signs nobody out, and still pokes.
    a.set_local_account_state_now(Some(signed_in_state("tok-2")));
    let pokes = a.local.cell.pokes();
    a.account_view_changed(&now, &bound(&now), a.signin_generation())
        .await;
    assert!(a.local.cell.with(|i| i.local_acct.is_some()));
    assert!(a.local.cell.pokes() > pokes);
}

/// An old view event cannot clear a later sign-in: the hook read the sign-in count before the view, and a sign-in
/// applied after that read wins over the logout.
#[tokio::test]
async fn an_old_unbinding_event_keeps_a_later_sign_in() {
    let n = node(|_, _| {});
    let a = &n.acct;
    let now = a.core.view();
    let signins = a.signin_generation();
    a.set_local_account_state_now(Some(signed_in_state("tok-1")));
    a.account_view_changed(&bound(&now), &now, signins).await;
    assert!(
        a.local.cell.with(|i| i.local_acct.is_some()),
        "the later sign-in stays"
    );
    assert!(!a.is_signed_out_marker());
    for later in [
        |a: &super::super::Account| a.set_entitlement_token("tok-3"),
        |a: &super::super::Account| {
            a.sync_local_account_from_binding(bound(&a.core.view()).account.as_ref())
        },
    ] {
        let signins = a.signin_generation();
        later(a);
        a.account_view_changed(&bound(&now), &now, signins).await;
        assert!(a.local.cell.with(|i| i.local_acct.is_some()));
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
