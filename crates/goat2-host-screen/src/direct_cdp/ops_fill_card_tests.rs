//! fill_card in a real browser: the payment card goes into the payment fields and never into the gift card, loyalty or
//! voucher fields of the same checkout. The full table of field names is in browser-core's fillCard.test.ts.

use super::DirectCdpTabPort;
use super::ops_fill_tests::{
    assert_fenced, evaluate, filled, in_child_frame, secure_site, site, typed_until,
};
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

async fn close(port: &DirectCdpTabPort, tab: Value) {
    ok_parts(send(port, json!({"op": "close", "tabRef": tab})).await);
}

fn card(tab: &Value, origin: &str) -> Value {
    json!({"op": "fill_card", "tabRef": tab, "origin": origin, "number": NUMBER,
        "expiryMonth": "7", "expiryYear": "2031", "cvc": "839", "name": "Jun Kim"})
}

#[tokio::test]
async fn a_payment_card_never_goes_into_gift_loyalty_or_voucher_fields() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let form = match path {
            "/mixed" => MIXED,
            "/either" => EITHER,
            "/gift" => GIFT,
            _ => "",
        };
        ("text/html".to_owned(), Vec::new(), page(form))
    }))
    .await;
    let origin = server.url("");
    let fill = async |path: &str| {
        let tab = open(&port, &server.url(path)).await;
        let (_, value) = ok_parts(send(&port, card(&tab, &origin)).await);
        (value.unwrap(), tab)
    };

    let (gift, tab) = fill("/gift").await;
    assert_eq!(gift["filled"], Value::Bool(false), "{gift}");
    assert_eq!(gift["filledFields"], json!([]));
    // Nothing was typed, so the page stays readable, and its fields are empty.
    let held = "[...document.querySelectorAll('input')].map((el) => el.value.length)";
    assert_eq!(evaluate(&port, &tab, held).await, Ok(json!([0, 0])));
    close(&port, tab).await;

    let (mixed, _) = fill("/mixed").await;
    assert_eq!(mixed["delivery"], "complete", "{mixed}");
    let all = format!("||||{NUMBER}|07%2F31|839|Jun%20Kim");
    assert_eq!(typed_until(&server, 1).await, [all], "{mixed}");
    let (either, _) = fill("/either").await;
    let parts = json!(["number", "expMonth", "expYear", "cvc"]);
    assert_eq!(either["filledFields"], parts);
    let some = format!("{NUMBER}|07%2F31|839");
    assert_eq!(typed_until(&server, 2).await[1], some);
    port.shutdown().await;
}

/// A gateway's page: one frame for the number, one for the rest, with a hidden number field a person never sees. A frame
/// with a query tells its own name instead of its field's.
const GATEWAY: &str = r##"<script>document.write(location.pathname === "/number" ? '<input id="num" autocomplete="cc-number">'
  : '<input id="exp" autocomplete="cc-exp"><input id="cvc" autocomplete="cc-csc"><input id="trap" autocomplete="cc-number" style="display:none">');
for (const el of document.querySelectorAll("input")) { el.id = location.search.slice(1) || el.id; track(el); }</script>"##;

/// A frame at this address.
fn frame(at: &str) -> String {
    format!(r##"<iframe src="https://{at}" style="width:400px;height:90px"></iframe>"##)
}

#[tokio::test]
async fn a_gateway_frame_gets_only_the_parts_it_shows_and_only_on_the_cards_own_page() {
    let Some(port) = port_or_skip() else { return };
    let (log, _, _) = site(None).await;
    let (number, rest) = (
        frame("pay.gateway.localhost/number"),
        frame("pay.gateway.localhost/rest"),
    );
    let (members, moving) = ("ads.shop.localhost", "promo.shop.localhost");
    let both = format!("{number}{rest}");
    let moves = r##"<script>location.replace("https://pay.gateway.localhost/number")</script>"##;
    let own = r##"<input style="display:none" autocomplete="cc-name"><input id="holder" autocomplete="cc-name"><script>track(holder)</script>"##;
    let shop = async |body: &str| {
        let page = format!(r##"<input aria-label="Member email">{body}"##);
        let hosts = [
            ("www.shop.localhost", &*page),
            (members, &both),
            (moving, moves),
            ("pay.gateway.localhost", GATEWAY),
            ("eu.pay.gateway.localhost", GATEWAY),
        ];
        secure_site(&port, &log, &hosts).await
    };
    let fill = |tab: &Value| card(tab, "https://www.shop.localhost");

    // A second number field nobody can see, or one for a gift card, comes first and gets nothing.
    let other = frame("eu.pay.gateway.localhost/number?other");
    let gift = frame("pay.gateway.localhost/number?type=giftcard");
    let hidden = |style: &str| format!(r##"<div style="{style}">{other}</div>"##);
    let cases = [
        hidden("opacity:0"),
        hidden("height:0;overflow:auto"),
        hidden("position:fixed;top:0;left:100%"),
        format!(r##"<div style="position:relative;overflow:auto;height:100px">{}</div>"##, hidden("position:absolute;left:-9999px")),
        format!(r##"<div><template shadowrootmode="open"><div style="height:0;overflow:hidden"><slot></slot></div></template>{other}</div>"##),
        format!(r##"<form><input type="hidden" name="id"><div class="payment-method--giftcard">{other}</div></form>{gift}"##),
        // A dialog over the page is not cut by the box it was written in, and a voucher order still takes a card.
        r##"<div class="voucher-checkout" style="height:0;overflow:hidden"><div style="position:fixed;top:0">"##.to_owned(),
    ];
    for (round, first) in cases.iter().enumerate() {
        let before = round * 4;
        let tab = shop(&format!("{own}{first}{both}")).await;
        let (_, seen) = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
        let seen = seen.unwrap();
        let mut elements = seen["elements"].as_array().unwrap().iter();
        assert!(!elements.any(in_child_frame), "{seen}");
        let all = json!(["complete", ["number", "expMonth", "expYear", "cvc", "name"]]);
        assert_eq!(filled(&port, fill(&tab)).await, all, "{first}");
        let mut got = typed_until(&log, before + 4).await.split_off(before);
        got.sort();
        let num = format!("num={NUMBER}");
        assert_eq!(
            got,
            ["cvc=839", "exp=07%2F31", "holder=Jun%20Kim", &num],
            "{first}"
        );
        assert_fenced(&port, &tab).await;
        close(&port, tab).await;
    }

    // Nothing is typed, and the ref stays usable, unless exactly one form clearly takes the card.
    let field = r##"<input id="holder" autocomplete="cc-number"><script>track(holder)</script>"##;
    let two_forms = format!("<form><input autofocus></form><form>{field}</form>");
    let late = other.replace(
        "<iframe",
        r##"<p style="height:9000px"></p><iframe loading="lazy""##,
    );
    for (body, reason) in [
        (format!("{own}{rest}"), "card_form_unclear"),
        (format!("{own}{number}{other}"), "card_form_unclear"),
        (format!("{field}{number}"), "card_form_unclear"),
        (format!("{both}{late}"), "card_form_unclear"),
        (format!("{own}{gift}"), "card_form_unclear"),
        (format!("{own}{}", hidden("opacity:0")), "card_form_unclear"),
        // The person's cursor is in another form than the page's own card.
        (format!("{two_forms}{number}"), "card_form_unclear"),
        (
            format!("{two_forms}{}", hidden("opacity:0")),
            "card_form_unclear",
        ),
        (frame(members), "top_origin_mismatch"),
        (frame(moving), "top_origin_mismatch"),
    ] {
        let tab = shop(&body).await;
        let answer = refusal(send(&port, fill(&tab)).await);
        assert_eq!(answer, reason, "{body}");
        close(&port, tab).await;
    }
    let count = cases.len() * 4;
    assert_eq!(typed_until(&log, count).await.len(), count);
    port.shutdown().await;
}
