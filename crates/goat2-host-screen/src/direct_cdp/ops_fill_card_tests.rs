//! fill_card in a real browser: the payment card goes into the payment fields and never into the gift card, loyalty or
//! voucher fields of the same checkout. The full table of field names is in browser-core's fillCard.test.ts.

use super::test_support::*;
use serde_json::{Value, json};
use std::sync::Arc;

const NUMBER: &str = "4111111111111111";

/// A checkout that asks for a gift card and a loyalty card before the payment card, which has no autocomplete hints.
const MIXED: &str = r##"<form id="gift-card-order">
<input name="giftCardNumber" autocomplete="cc-number"><input id="gift-card-security-code">
<input aria-label="Loyalty card number"><input placeholder="Voucher code" name="card_number">
<input name="cardNumber"><input name="expiry" placeholder="MM / YY"><input name="securityCode"><input name="cardholder"></form>"##;
/// One field for either kind of card, in an order whose own id says gift.
const EITHER: &str = r##"<form><input id="gift-order-1842-card-number" name="giftCardNumber" aria-label="Credit or gift card number">
<input autocomplete="cc-exp"><input id="gift-card-order-cvv"></form>"##;
/// Only a gift card is asked for.
const GIFT: &str = r##"<form><input id="eGiftCardNumber" autocomplete="cc-number"><input name="giftCardCvv" autocomplete="cc-csc"></form>"##;

/// The form with a script that tells the server, once, what the fields hold when the fill is done.
fn page(form: &str) -> String {
    format!(
        r##"<!doctype html>{form}<script>
document.addEventListener("input", () => queueMicrotask(() =>
  fetch("/got?" + [...document.querySelectorAll("input")].map((el) => encodeURIComponent(el.value)).join("|"))), {{ once: true }});
</script>"##
    )
}

#[tokio::test]
async fn a_payment_card_never_goes_into_gift_loyalty_or_voucher_fields() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let form = match path {
            "/mixed" => MIXED,
            "/either" => EITHER,
            _ => "",
        };
        ("text/html".to_owned(), Vec::new(), page(form))
    }))
    .await;
    let origin = server.url("");
    let fill = |path: &'static str| {
        let (port, server, origin) = (&port, &server, &origin);
        async move {
            let tab = open(port, &server.url(path)).await;
            let card = json!({"op": "fill_card", "tabRef": tab, "origin": origin, "number": NUMBER,
                "expiryMonth": "7", "expiryYear": "2031", "cvc": "839", "name": "Jun Kim"});
            let (_, value) = ok_parts(send(port, card).await);
            value.unwrap()
        }
    };
    let told = |count: usize| {
        let server = &server;
        async move {
            let got = || -> Vec<String> {
                let hits = server.hits().into_iter();
                hits.filter_map(|(path, _)| Some(path.strip_prefix("/got?")?.replace("%2F", "/")))
                    .collect()
            };
            eventually(|| async { got().len() >= count }).await;
            got()
        }
    };

    let mixed = fill("/mixed").await;
    assert_eq!(mixed["delivery"], "complete", "{mixed}");
    assert_eq!(
        told(1).await,
        [format!("||||{NUMBER}|07/31|839|Jun%20Kim")],
        "{mixed}"
    );
    let either = fill("/either").await;
    assert_eq!(
        either["filledFields"],
        json!(["number", "expMonth", "expYear", "cvc"])
    );
    assert_eq!(told(2).await[1], format!("{NUMBER}|07/31|839"));
    port.shutdown().await;
}

#[tokio::test]
async fn a_form_that_only_asks_for_a_gift_card_stays_empty() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_: &str| {
        ("text/html".to_owned(), Vec::new(), page(GIFT))
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let card = json!({"op": "fill_card", "tabRef": tab, "origin": server.url(""), "number": NUMBER,
        "expiryMonth": "7", "expiryYear": "2031", "cvc": "839", "name": "Jun Kim"});
    let (_, value) = ok_parts(send(&port, card).await);
    let value = value.unwrap();
    assert_eq!(value["filled"], Value::Bool(false), "{value}");
    assert_eq!(value["filledFields"], json!([]));
    let expression = "[...document.querySelectorAll('input')].map((el) => el.value.length)";
    let read = json!({"op": "evaluate", "tabRef": tab, "expression": expression});
    let (_, held) = ok_parts(send(&port, read).await);
    assert_eq!(held.unwrap()["result"], json!([0, 0]));
    port.shutdown().await;
}
