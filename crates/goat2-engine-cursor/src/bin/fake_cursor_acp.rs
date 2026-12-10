//! Offline Cursor ACP fixture. Each line is a JSON-RPC message.
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn emit(value: Value) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()
}
fn log(value: &Value) -> io::Result<()> {
    if let Some(path) = std::env::var_os("FAKE_CURSOR_LOG") {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        writeln!(file, "{value}")?;
    }
    Ok(())
}
fn reply(id: &Value, result: Value) -> io::Result<()> {
    emit(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn update(update: Value) -> io::Result<()> {
    emit(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"cursor-session","update":update}}),
    )
}
fn finish(id: &Value) -> io::Result<()> {
    update(
        json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking"}}),
    )?;
    update(
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello from Cursor"}}),
    )?;
    update(
        json!({"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Read file","kind":"read","status":"in_progress"}),
    )?;
    update(json!({"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed"}))?;
    update(json!({"sessionUpdate":"usage_update","used":123,"size":1000}))?;
    reply(id, json!({"stopReason":"end_turn"}))
}
fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let scenario = std::env::var("FAKE_CURSOR_SCENARIO").unwrap_or_default();
    let grok = std::env::var("FAKE_CURSOR_IDENTITY").is_ok_and(|v| v == "grok");
    log(&json!({"argv": args, "configDir": std::env::var("CURSOR_CONFIG_DIR").ok()}))?;
    if args.iter().any(|s| s == "login") {
        println!("Open https://cursor.example.test/login to sign in");
        return Ok(());
    }
    if args.iter().any(|s| s == "logout") {
        println!("Logged out");
        return Ok(());
    }
    if args.iter().any(|s| s == "--version") {
        println!("{} 2026.12.01", if grok { "grok" } else { "cursor-agent" });
        return Ok(());
    }
    if args.iter().any(|s| s == "--list-models") {
        println!(
            "Available models:

test-model - Test model (current)
other-model - Other model"
        );
        return Ok(());
    }
    if args.iter().any(|s| s == "status") {
        println!(
            "{}",
            if scenario == "auth" {
                "Not logged in"
            } else {
                "Logged in as test@example.test"
            }
        );
        return Ok(());
    }
    let mut pending: Option<Value> = None;
    for line in io::stdin().lock().lines() {
        let line = line?;
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        log(&msg)?;
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        match method {
            "initialize" => reply(
                &id,
                json!({"protocolVersion":1,"agentInfo":{"name":if grok {"grok"} else {"cursor-agent"},"version":"2026.12.01"},"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true},"mcpCapabilities":{"http":true}}}),
            )?,
            "authenticate" => reply(&id, json!({}))?,
            "session/new" | "session/load" => {
                if scenario == "auth" {
                    emit(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Authentication required"}}),
                    )?;
                } else {
                    let modes = if scenario == "ask-mode" {
                        json!([{"id":"agent","name":"Agent"},{"id":"ask","name":"Ask"}])
                    } else {
                        json!([{"id":"agent","name":"Agent"},{"id":"ask","name":"Ask"},{"id":"plan","name":"Plan"}])
                    };
                    reply(
                        &id,
                        json!({"sessionId":"cursor-session","modes":{"currentModeId":"agent","availableModes":modes},"configOptions":[{"id":"model","name":"Model","type":"select","currentValue":"test-model","options":[{"value":"test-model","name":"Test model"}]}]}),
                    )?;
                }
            }
            "session/set_mode" | "session/set_config_option" => reply(&id, json!({}))?,
            "cursor/list_available_models" => reply(
                &id,
                json!({"models":[{"value":"test-model","name":"Test model","configOptions":[]}]}),
            )?,
            "session/prompt" => match scenario.as_str() {
                "crash" => return Ok(()),
                "hang" => {
                    // Proof for the test that the prompt is running before it interrupts.
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"working"}}),
                    )?;
                    pending = Some(id);
                }
                "permission" | "question" | "plan" => {
                    let (method, params) = match scenario.as_str() {
                        "permission" => (
                            "session/request_permission",
                            json!({"sessionId":"cursor-session","toolCall":{"toolCallId":"permission-1","title":"rm -rf build","kind":"execute","rawInput":{"command":"rm -rf build"}},"options":[{"optionId":"allow-once","name":"Allow once","kind":"allow_once"},{"optionId":"allow-always","name":"Allow always","kind":"allow_always"},{"optionId":"reject-once","name":"Reject","kind":"reject_once"}]}),
                        ),
                        "question" => (
                            "cursor/ask_question",
                            json!({"sessionId":"cursor-session","questions":[{"id":"q1","question":"Which?","options":[{"id":"a","label":"A"}]}]}),
                        ),
                        _ => (
                            "cursor/create_plan",
                            json!({"sessionId":"cursor-session","plan":"Do the work"}),
                        ),
                    };
                    pending = Some(id);
                    emit(json!({"jsonrpc":"2.0","id":900,"method":method,"params":params}))?;
                }
                "todos" => {
                    emit(
                        json!({"jsonrpc":"2.0","method":"cursor/update_todos","params":{"sessionId":"cursor-session","todos":[{"id":"1","content":"Do work","status":"pending"}]}}),
                    )?;
                    finish(&id)?;
                }
                _ => finish(&id)?,
            },
            "session/cancel" => {
                if let Some(id) = pending.take() {
                    reply(&id, json!({"stopReason":"cancelled"}))?;
                }
            }
            "" if id == json!(900) => {
                if let Some(id) = pending.take() {
                    finish(&id)?;
                }
            }
            _ if !id.is_null() => reply(&id, json!({}))?,
            _ => {}
        }
    }
    Ok(())
}
