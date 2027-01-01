use super::super::tests::{assert_outcomes, open_page, run_op, selector};
use crate::direct_cdp::test_support::*;
use serde_json::json;

const ACCURACY: &str = r#"<!doctype html><style>input,textarea,div[contenteditable]{width:120px;font:14px monospace}</style>
<input id="text"><textarea id="area" rows="3"></textarea><div id="rich" contenteditable></div><input id="mail" type="email"><label id="label">Name <input id="labelled"></label>
<span id="wrap"><input id="wrapped"></span><iframe id="frame" srcdoc="<input id='framed' style='width:60px'>"></iframe>
<input id="long"><div id="edit" contenteditable>old</div><input id="upper" oninput="this.value = this.value.toUpperCase()"><input id="range" type="range" max="100">
<input id="pass" type="password" value="before"><input id="kept" value="old" oninput="this.value = 'old'"><input id="mixes" value="0123456789" oninput="this.value = '01234' + this.value + '56789'">
<input id="goes" oninput="this.remove()"><input id="asks" onchange="confirm('Sure?')"><div id="slides" contenteditable>old</div>
<div id="hands" contenteditable oninput="send.focus()">old</div><button id="send" onclick="this.textContent = 'pressed'">Send</button><div id="returns" contenteditable oninput="this.textContent = 'old'">old</div>
<div id="hint" contenteditable><span contenteditable="false" style="user-select:none">Type here</span><br></div><script>addEventListener('beforeinput', (e) => { if (e.target === slides) getSelection().collapseToEnd(); }, true);</script>
<div class="CodeMirror"><textarea id="code"></textarea></div><input id="leaves" oninput="location = '/next'">"#;

/// type_text with a target adds to the end of a field, and set_value puts its own text in place of all the old one. Only
/// the value that was asked for confirms it.
#[tokio::test]
async fn typed_text_goes_to_the_end_and_a_set_value_is_confirmed_by_what_the_field_holds() {
    let Some(port) = port_or_skip() else { return };
    let (_server, tab) = open_page(&port, ACCURACY).await;
    let run = async |op: &str, id: &str, text: &str| {
        let op = json!({"op": op, "target": selector(id), "text": text});
        serde_json::to_value(run_op(&port, &tab, op).await).unwrap()
    };
    let read = async |expression: &str| {
        let op = json!({"op": "evaluate", "expression": expression});
        ok_parts(run_op(&port, &tab, op).await).1.unwrap()["result"].clone()
    };
    let chunks = ["A", "B", "C", "D"].map(|letter| letter.repeat(10));
    for (id, held) in [
        ("#text", "text.value"),
        ("#area", "area.value"),
        ("#rich", "rich.textContent"),
        ("#mail", "mail.value"),
        ("#label", "labelled.value"),
        ("#wrap", "wrapped.value"),
        (
            "#framed",
            "frame.contentDocument.querySelector('input').value",
        ),
    ] {
        for chunk in &chunks {
            assert_eq!(run("type_text", id, chunk).await["kind"], "ok", "{id}");
        }
        assert_eq!(read(held).await, chunks.concat(), "{id}");
    }
    for (id, held) in [("#long", "long.value"), ("#edit", "edit.innerText")] {
        for round in 0..30 {
            let text = format!("value {round} with enough text to cross the middle");
            let said = run("set_value", id, &text).await;
            assert_eq!(read(held).await, text, "{id}");
            assert_eq!(said["value"]["matches"], true, "{id} {said}");
            assert_eq!(said["value"]["_verification"]["verdict"], "confirmed");
        }
    }
    for (id, text, matches) in [
        ("#upper", "abc", json!(false)),
        ("#upper", "XYZ", json!(true)),
        ("#range", "500", json!(false)),
        ("#pass", "after", json!(true)),
        ("#long", "", json!(true)),
        ("#edit", "a\nb", json!(true)),
        ("#hint", "new", json!(true)),
        // Nothing says what a field that is gone, a code editor or a page that left holds.
        ("#goes", "new", json!(null)),
        ("#code", "new", json!(null)),
        ("#leaves", "new", json!(null)),
    ] {
        let said = run("set_value", id, text).await;
        assert_eq!(said["kind"], "ok", "{id} {said}");
        assert_eq!(said["value"]["matches"], matches, "{id} {said}");
        let verdict = said["value"]["_verification"]["verdict"] == "confirmed";
        assert_eq!(verdict, matches == true, "{id} {said}");
    }
    let (_server, tab) = open_page(&port, ACCURACY).await;
    // A selection that is gone stops the first input, and no line follows it into the old text.
    let cases = [
        ("#kept", "new", "differs"),
        ("#mixes", "new", "lost_channel"),
        ("#slides", "a\nb", "lost_channel"),
        ("#slides", "\nb", "lost_channel"),
        ("#hands", "a\nb", "lost_channel"),
        ("#returns", "a\nb", "lost_channel"),
        ("#asks", "new", "ok"),
    ]
    .map(|(id, text, said)| {
        let op = json!({"op": "set_value", "target": selector(id), "text": text});
        (op, said)
    });
    assert_outcomes(&port, &tab, cases).await;
    let read = json!({"op": "evaluate", "expression": "[slides, send, returns].map((e) => e.innerText) + asks.value"});
    let held = ok_parts(run_op(&port, &tab, read).await).1.unwrap();
    assert_eq!(held["result"], "old,Send,oldnew");
    port.shutdown().await;
}
