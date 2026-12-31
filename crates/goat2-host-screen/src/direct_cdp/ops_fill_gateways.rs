//! Card fields inside payment gateway frames. An agent never sees these frames: a card fill finds them itself. Each one
//! is asked, without any value, which parts of a card it has visible fields for, and is then sent those parts only. The
//! card stays bound to the page: every document around such a frame has the card's own origin.

use super::*;
use crate::direct_cdp::oopif::{CardGateway, card_gateways};
use futures_util::future::join_all;
use std::time::Duration;
use tokio::time::timeout;

/// A part's key in the fill script's arguments, and its name in the answer.
const PARTS: [(&str, &str); 5] = [
    ("number", "number"),
    ("expiryMonth", "expMonth"),
    ("expiryYear", "expYear"),
    ("cvc", "cvc"),
    ("name", "name"),
];

pub(super) struct GatewayFill {
    pub(super) gateway: CardGateway,
    pub(super) values: FillValues,
}

/// How long the frames may take to say which parts they ask for.
const ASK_BUDGET: Duration = Duration::from_secs(3);

/// The page's payment form is in frames, and it is not clear that exactly one form takes this card.
const UNCLEAR: &str = "card_form_unclear";

/// Which frame gets the number, from what each one asks for (None: it did not answer) and whether the page has a field
/// for it. None: the page alone gets the card. A second form, a silent frame, or no field for the number at all could
/// mean another form than the one the person looks at.
fn choose(page: bool, asked: &[Option<Vec<String>>]) -> Result<Option<usize>, &'static str> {
    let has_number = |parts: &Option<Vec<String>>| parts.iter().flatten().any(|p| p == "number");
    let numbers: Vec<usize> = (0..asked.len())
        .filter(|at| has_number(&asked[*at]))
        .collect();
    match (page, numbers.as_slice()) {
        _ if asked.contains(&None) => Err(UNCLEAR),
        (false, [frame]) => Ok(Some(*frame)),
        (true, []) => Ok(None),
        _ => Err(UNCLEAR),
    }
}

/// Moves the parts that gateway frames ask for out of values. All of them go to one gateway, the frame with the number
/// first. on is where the page's own fields are.
pub(super) async fn take_parts(
    handle: &TabHandle,
    on: &TabHandle,
    values: &mut FillValues,
) -> Result<Vec<GatewayFill>, Value> {
    let card_origin = values.args["origin"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let found = card_gateways(handle, &card_origin).await;
    if found.silent {
        return Err(refused(UNCLEAR));
    }
    if found.shown.is_empty() && !found.left_out && !found.unused {
        return Ok(Vec::new());
    }
    let args_for = |gateway: &CardGateway| {
        let ancestors = vec![card_origin.as_str(); gateway.depth];
        json!({"kind": "card", "origin": gateway.origin, "ancestors": ancestors, "seen": true})
    };
    let ask = async |on: &TabHandle, mut probe: Value| -> Option<Vec<String>> {
        probe["probe"] = json!(true);
        probe["seen"] = json!(true);
        for (key, _) in PARTS {
            probe[key] = json!("");
        }
        let answer = timeout(ASK_BUDGET, on.call_world(&PROVEN_FILL_FN, &[probe])).await;
        let answer = answer.ok()?.ok()?;
        Some(serde_json::from_value(answer["filledFields"].clone()).unwrap_or_default())
    };
    // The form a fill types into, and then any form of the page.
    let near = json!({"kind": "card", "origin": card_origin, "id": values.args["id"]});
    let anywhere = json!({"kind": "card", "origin": card_origin, "wide": true});
    let has_number = |parts: Vec<String>| parts.iter().any(|part| part == "number");
    let near = ask(on, near).await.map(has_number);
    let page = ask(on, anywhere).await.map(has_number);
    let (Some(near), Some(page)) = (near, page) else {
        return Err(refused(UNCLEAR));
    };
    let asked = join_all(found.shown.iter().map(|g| ask(&g.on, args_for(g)))).await;
    let chosen = choose(near || page, &asked);
    let nothing_asks = asked
        .iter()
        .all(|parts| parts.as_ref().is_some_and(Vec::is_empty));
    if found.left_out && !near && !page && nothing_asks {
        return Err(refused("top_origin_mismatch"));
    }
    values.args["seen"] = json!(true);
    let Some(chosen) = chosen.map_err(refused)? else {
        return match near {
            true => Ok(Vec::new()),
            false => Err(refused(UNCLEAR)),
        };
    };
    let mut frames: Vec<_> = found.shown.into_iter().zip(asked).collect();
    let first = frames.remove(chosen);
    let origin = first.0.origin.clone();
    let mut fills = Vec::new();
    for (gateway, asked) in std::iter::once(first).chain(frames) {
        let asked = asked.unwrap_or_default();
        if gateway.origin != origin || asked.is_empty() {
            continue;
        }
        let mut args = args_for(&gateway);
        for (key, name) in PARTS {
            if asked.iter().any(|field| field == name) {
                args[key] = values.args[key].take();
            }
        }
        let values = FillValues {
            args,
            secrets: Vec::new(),
        };
        fills.push(GatewayFill { gateway, values });
    }
    values.args["rest"] = json!(true);
    Ok(fills)
}

pub(super) fn has_parts(values: &FillValues) -> bool {
    PARTS.iter().any(|(key, _)| values.args[*key].is_string())
}

/// One answer for the page and its gateway frames.
pub(super) fn joined(answers: &[Value]) -> Value {
    let typed = |name: &&str| {
        let mut fields = answers
            .iter()
            .filter_map(|a| a["filledFields"].as_array())
            .flatten();
        fields.any(|field| field == *name)
    };
    let filled: Vec<&str> = PARTS.iter().map(|(_, name)| *name).filter(typed).collect();
    let delivery = match filled.len() {
        0 => "none",
        n if n == PARTS.len() => "complete",
        _ => "partial",
    };
    json!({"delivery": delivery, "filledFields": filled})
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_card_goes_to_the_one_form_with_a_number_field_or_nowhere() {
        let asks = |parts: &[&str]| Some(parts.iter().map(|part| (*part).to_owned()).collect());
        let (none, cvc, number) = (asks(&[]), asks(&["cvc"]), asks(&["number"]));
        for (page, frames, wanted) in [
            (false, vec![&none, &cvc, &number], Ok(Some(2))),
            (true, vec![&none, &cvc], Ok(None)),
            (false, vec![&none], Err(super::UNCLEAR)),
            (false, vec![], Err(super::UNCLEAR)),
            (false, vec![&none, &cvc], Err(super::UNCLEAR)),
            (true, vec![&number], Err(super::UNCLEAR)),
            (false, vec![&number, &number], Err(super::UNCLEAR)),
            (false, vec![&number, &None], Err(super::UNCLEAR)),
        ] {
            let frames: Vec<_> = frames.into_iter().cloned().collect();
            assert_eq!(super::choose(page, &frames), wanted, "{page} {frames:?}");
        }
    }
}
