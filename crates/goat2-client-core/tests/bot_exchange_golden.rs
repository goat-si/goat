//! Replays the vectors of bot-to-bot conversations (tests/fixtures/bot-exchange.json) through the Rust client core. The
//! same file runs in packages/goat2-client/src/botExchangeGolden.test.ts.

use goat2_client_core::domains::bot_session::{
    announces_bot_exchange, project_bot_exchange_cards, project_bot_exchange_rows,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;

fn read<T: DeserializeOwned>(input: &Value) -> T {
    serde_json::from_value(input.clone()).expect("input")
}

#[test]
fn rust_gives_the_shared_answers_for_bot_exchanges() {
    golden::replay(
        include_str!("fixtures/bot-exchange.json"),
        &[
            ("announces", |input| {
                let state = golden::text(input, "state");
                json!(announces_bot_exchange(input["shown"].as_str(), state))
            }),
            ("cards", |input| {
                json!(project_bot_exchange_cards(&read(input)))
            }),
            ("rows", |input| {
                json!(project_bot_exchange_rows(&read(input)))
            }),
        ],
    );
}
