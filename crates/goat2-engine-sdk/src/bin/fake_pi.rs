//! Deterministic Pi RPC peer for integration tests. Never connects to a provider.
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn emit(value: Value) {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &value).unwrap();
    writeln!(out).unwrap();
    out.flush().unwrap();
}

fn response(request: &Value, data: Value) {
    emit(
        json!({"type":"response", "id":request["id"], "command":request["type"], "success":true, "data":data}),
    );
}

fn finish(text: &str, aborted: bool) {
    let message = json!({"role":"assistant", "content":[{"type":"text", "text":text}], "stopReason":if aborted {"aborted"} else {"stop"}, "timestamp":1});
    if !text.is_empty() {
        emit(json!({"type":"message_start", "message":message}));
        emit(
            json!({"type":"message_update", "message":message, "assistantMessageEvent":{"type":"text_delta", "contentIndex":0, "delta":text}}),
        );
        emit(json!({"type":"message_end", "message":message}));
    }
    emit(json!({"type":"agent_end", "messages":[message]}));
    emit(json!({"type":"agent_settled", "aborted":aborted}));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        if let Ok(stderr_version) = std::env::var("FAKE_PI_VERSION_STDERR") {
            eprintln!("{stderr_version}");
        } else if std::env::var("FAKE_PI_VERSION_EMPTY").is_ok() {
            // Intentionally print nothing to stdout or stderr.
        } else if std::env::var("FAKE_PI_VERSION_WHITESPACE").is_ok() {
            print!("   \n\t ");
            eprint!("  \n ");
        } else {
            println!("0.0.0-fake");
        }
        return;
    }
    // FAKE_PI_RECORD: append the launch arguments, then every stdin line as it arrives, before it
    // is handled (the send-gate tests read what Pi really received).
    let record = std::env::var_os("FAKE_PI_RECORD");
    let note = |line: &str| {
        if let Some(path) = &record
            && let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
        {
            let _ = writeln!(file, "{line}");
        }
    };
    note(&json!({ "argv": args }).to_string());
    let mut session = args
        .windows(2)
        .find(|w| w[0] == "--fork")
        .map(|w| {
            if std::env::var("FAKE_PI_FORK_SAME_SESSION").is_ok() {
                w[1].clone()
            } else if let Ok(custom) = std::env::var("FAKE_PI_FORK_SESSION_FILE") {
                custom
            } else {
                format!("{}.forked", w[1])
            }
        })
        .or_else(|| {
            args.windows(2)
                .find(|w| w[0] == "--session")
                .map(|w| w[1].clone())
        })
        .unwrap_or_else(|| "/tmp/fake-pi-session.jsonl".into());
    let mut active = false;
    let mut pending = false;
    let mut pending_prompt = None::<Value>;
    let mut pending_compact = None::<Value>;
    // A start prompt whose reply is held until the next steer arrives.
    let mut held_start = None::<(Value, String)>;
    let mut reject_abort = false;
    let mut structured = false;
    let mut batch = false;
    let mut batch_answers: Vec<String> = Vec::new();
    let mut model_provider = "fake".to_owned();
    let mut model_id = "fake-model".to_owned();
    let mut thinking = "off".to_owned();
    let mut tier = "default".to_owned();
    let mut recover_compaction = 0;
    let mut background = "";
    let mut background_answer = "missing";
    let mut usage_case = false;
    let mut high_usage_case = false;
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        note(&line);
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let kind = request["type"].as_str().unwrap_or("");
        match kind {
            "get_state" => {
                if std::env::var("FAKE_PI_STATE_ERROR").is_ok() {
                    emit(
                        json!({"type":"response","id":request["id"],"command":"get_state","success":false,"error":"state unavailable: Bearer sk-proj-SECRET123"}),
                    );
                    continue;
                }
                if recover_compaction == 4 {
                    emit(json!({"type":"agent_start"}));
                }
                response(
                    &request,
                    json!({"sessionId":"fake-session", "sessionFile":session, "isStreaming":if recover_compaction > 0 { false } else { active }, "isCompacting":recover_compaction == 1, "pendingMessageCount":if recover_compaction == 2 { 1 } else { 0 }, "model":{"provider":model_provider, "id":model_id, "contextWindow":1000}, "thinkingLevel":thinking}),
                );
                if recover_compaction > 0 {
                    if recover_compaction != 3 && recover_compaction != 4 {
                        emit(json!({"type":"compaction_start", "reason":"auto"}));
                    }
                    let resumed_agent = recover_compaction == 4;
                    recover_compaction = 0;
                    if !resumed_agent {
                        emit(json!({"type":"compaction_end", "reason":"auto", "willRetry":true}));
                        emit(json!({"type":"agent_start"}));
                    }
                    finish("recovered", false);
                    active = false;
                }
                if background == "subagent" {
                    let snapshot = json!({"runs":[{"id":"run-1","state":"complete","children":[{"id":"child-1","kind":"step","agent":"worker","state":"complete"}]}]});
                    emit(
                        json!({"type":"extension_ui_request","method":"setWidget","widgetKey":"subagent-async","widgetLines":[format!("PI_SUBAGENT_ASYNC_JSON:{snapshot}")]}),
                    );
                    background = "";
                } else if background == "dialog" {
                    emit(
                        json!({"type":"extension_ui_request","id":"background-1","method":"confirm","title":"Background approval"}),
                    );
                    background = "";
                } else if background == "wake" {
                    emit(json!({"type":"agent_start"}));
                    finish("native wake", false);
                    background = "";
                } else if background == "wake-drop" {
                    emit(json!({"type":"agent_start"}));
                    emit(
                        json!({"type":"extension_ui_request","id":"drop-wake","method":"confirm","title":"Drop wake"}),
                    );
                    background = "";
                }
            }
            "get_available_models" => response(
                &request,
                json!({"models":[{"provider":"fake", "id":"fake-model", "name":"Fake model", "reasoning":false}, {"provider":"vendor/nested", "id":"custom/model", "name":"Slash model"}]}),
            ),
            // A fake-pi-commands.json in the working folder wins, then FAKE_PI_COMMANDS (JSON data);
            // FAKE_PI_COMMANDS_ERROR fails the read.
            "get_commands" => {
                if std::env::var("FAKE_PI_COMMANDS_ERROR").is_ok() {
                    emit(
                        json!({"type":"response","id":request["id"],"command":"get_commands","success":false,"error":"commands unavailable"}),
                    );
                    continue;
                }
                let mut data = std::fs::read_to_string("fake-pi-commands.json")
                    .ok()
                    .or_else(|| std::env::var("FAKE_PI_COMMANDS").ok())
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok())
                    .unwrap_or_else(|| json!({"commands":[]}));
                // A discovery Pi must never see a caller's GOAT_* names (tests look for this entry).
                if std::env::var_os("GOAT_MCP_URL").is_some()
                    && let Some(list) = data.get_mut("commands").and_then(Value::as_array_mut)
                {
                    list.push(json!({"name":"goat-env-leaked"}));
                }
                response(&request, data)
            }
            "get_session_stats" => response(
                &request,
                if high_usage_case {
                    json!({"contextUsage":{"tokens":900,"contextWindow":1000}})
                } else if usage_case {
                    json!({"contextUsage":{"tokens":90,"contextWindow":1000}})
                } else {
                    json!({})
                },
            ),
            "set_model" => {
                model_provider = request["provider"].as_str().unwrap_or("").to_owned();
                model_id = request["modelId"].as_str().unwrap_or("").to_owned();
                response(&request, json!({}));
            }
            "set_thinking_level" => {
                thinking = request["level"].as_str().unwrap_or("").to_owned();
                response(&request, json!({}));
            }
            "clear_queue" => response(&request, json!({})),
            "compact" => {
                if std::env::var("FAKE_PI_COMPACT_UNSUPPORTED").is_ok() {
                    emit(
                        json!({"type":"response","id":request["id"],"command":"compact","success":false,"error":"Unknown command: compact (Bearer sk-secret-compact-0123)"}),
                    );
                    continue;
                }
                high_usage_case = false;
                let instructions = request
                    .get("customInstructions")
                    .and_then(Value::as_str)
                    .unwrap_or("none");
                if instructions == "reject" {
                    emit(
                        json!({"type":"response","id":request["id"],"command":"compact","success":false,"error":"compact rejected"}),
                    );
                    continue;
                }
                if active {
                    emit(json!({"type":"agent_settled"}));
                    active = false;
                }
                emit(json!({"type":"compaction_start","reason":"manual"}));
                if instructions == "wait" {
                    emit(
                        json!({"type":"extension_ui_request","id":"compact-wait","method":"input","title":"Compacting"}),
                    );
                    continue;
                }
                if instructions == "ack-first" {
                    response(&request, json!({}));
                }
                emit(
                    json!({"type":"compaction_end","reason":"manual","result":{"summary":instructions,"tokensBefore":100,"estimatedTokensAfter":10}}),
                );
                if instructions == "late" {
                    pending_compact = Some(request.clone());
                    emit(
                        json!({"type":"extension_ui_request","id":"compact-ack","method":"input","title":"Compact ACK barrier"}),
                    );
                    continue;
                }
                if instructions != "ack-first" {
                    response(&request, json!({}));
                }
            }
            "prompt"
                if request["message"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("inspect-attachments-size"))
                    && request
                        .pointer("/images/0/mimeType")
                        .and_then(Value::as_str)
                        != Some("image/jpeg") =>
            {
                let message = request["message"].as_str().unwrap_or_default();
                if message.starts_with("inspect-attachments-size-delta") {
                    emit(
                        json!({"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"begun"}}),
                    );
                } else if message.starts_with("inspect-attachments-size-tool") {
                    emit(
                        json!({"type":"tool_execution_start","toolCallId":"work","toolName":"read","args":{}}),
                    );
                }
                emit(
                    json!({"type":"response","id":request["id"],"command":"prompt","success":false,"error":"HTTP 413 Request Entity Too Large"}),
                );
            }
            "prompt" if active && request["streamingBehavior"] == "steer" => {
                if let Some((start, mode)) = held_start.take() {
                    if mode == "hold-start-reject" {
                        // The start is rejected after the steer was sent, then the steer is acked.
                        emit(
                            json!({"type":"response","id":start["id"],"command":"prompt","success":false,"error":"start refused"}),
                        );
                        response(&request, json!({"disposition":"queued"}));
                        active = false;
                    } else {
                        // The steer is queued before the start prompt's own user message.
                        response(&request, json!({"disposition":"queued"}));
                        emit(json!({"type":"agent_start"}));
                        emit(
                            json!({"type":"message_start","message":{"role":"user","content":[]}}),
                        );
                        response(&start, json!({}));
                    }
                    continue;
                }
                if request["message"] == "crash-steer" {
                    std::process::exit(23);
                }
                if request["message"].as_str().is_some_and(|s| {
                    s.starts_with("inspect-steer") || s.starts_with("/compact\n\n<context>")
                }) && (request["images"]
                    != json!([{"type":"image","data":"AAEC/w==","mimeType":"image/png"}])
                    || !request["message"]
                        .as_str()
                        .unwrap_or("")
                        .contains("[Attached image \"image.dat\" is saved at: /"))
                {
                    emit(
                        json!({"type":"response","id":request["id"],"command":"prompt","success":false,"error":"invalid steer images"}),
                    );
                } else if request["message"] == "decline-secret" {
                    emit(
                        json!({"type":"response","id":request["id"],"command":"prompt","success":false,"error":"refused: Bearer sk-proj-SECRET123"}),
                    );
                } else if request["message"] == "decline-steer" {
                    emit(
                        json!({"type":"response","id":request["id"],"command":"prompt","success":false,"error":"steer refused"}),
                    );
                } else {
                    response(&request, json!({"disposition":"queued"}));
                    if request["message"] == "read-steer" {
                        emit(
                            json!({"type":"message_start","message":{"role":"user","content":[]}}),
                        );
                        finish("read", false);
                        active = false;
                    } else if request["message"] == "finish-unread" {
                        finish("unread", false);
                        active = false;
                    }
                }
            }
            "steer" => response(&request, json!({})),
            "prompt" => {
                let text = request["message"].as_str().unwrap_or("");
                if text == "change-session" {
                    session = "/tmp/fake-pi-other.jsonl".into();
                    response(&request, json!({}));
                    finish("changed", false);
                    continue;
                }
                if text == "reject-secret" {
                    emit(
                        json!({"type":"response","id":request["id"],"command":"prompt","success":false,"error":"401 Incorrect API key provided: sk-proj-SECRET123"}),
                    );
                    continue;
                }
                if text == "crash" {
                    std::process::exit(23);
                }
                if text == "command-only" || text == "/computer off" {
                    response(&request, json!({"disposition":"handled"}));
                    continue;
                }
                if text == "/consumed-no-disposition" {
                    response(&request, json!({}));
                    continue;
                }
                if [
                    "compaction-recovery",
                    "pending-recovery",
                    "stale-recovery",
                    "stale-agent-recovery",
                ]
                .contains(&text)
                {
                    response(&request, json!({}));
                    active = true;
                    emit(json!({"type":"agent_start"}));
                    emit(json!({"type":"agent_settled"}));
                    recover_compaction = if text == "pending-recovery" {
                        2
                    } else if text == "stale-recovery" {
                        3
                    } else if text == "stale-agent-recovery" {
                        4
                    } else {
                        1
                    };
                    if recover_compaction == 3 {
                        emit(json!({"type":"compaction_start", "reason":"auto"}));
                    }
                    continue;
                }
                if text.starts_with("/goat-service-tier") {
                    tier = text
                        .strip_prefix("/goat-service-tier ")
                        .unwrap_or("default")
                        .to_owned();
                    response(&request, json!({"disposition":"handled"}));
                    continue;
                }
                if text == "late-ack" {
                    emit(json!({"type":"agent_start"}));
                    finish("late", false);
                    response(&request, json!({}));
                    continue;
                }
                if text == "dialog-before-ack" {
                    active = true;
                    pending = true;
                    pending_prompt = Some(request.clone());
                    emit(
                        json!({"type":"extension_ui_request", "id":"dialog-1", "method":"input", "title":"Question"}),
                    );
                    continue;
                }
                if text == "hold-start-reject" || text == "hold-start-user" {
                    active = true;
                    held_start = Some((request.clone(), text.to_owned()));
                    continue;
                }
                if text == "adopt-prompt" || text == "adopt-gated" {
                    if request["streamingBehavior"] != "steer" {
                        response(&request, json!({"badBehavior":true}));
                        finish("wrong behavior", false);
                    } else {
                        response(&request, json!({}));
                        active = true;
                        emit(json!({"type":"agent_start"}));
                        if text == "adopt-gated" {
                            emit(
                                json!({"type":"extension_ui_request","id":"adopt-gate","method":"confirm","title":"Release prompt"}),
                            );
                        } else {
                            finish("prompt received with steer", false);
                            active = false;
                        }
                    }
                    continue;
                }
                response(&request, json!({}));
                active = true;
                emit(json!({"type":"agent_start"}));
                emit(json!({"type":"turn_start"}));
                // Pi opens every run with the prompt's own user message.
                let user = json!({"role":"user","content":[{"type":"text","text":text}]});
                emit(json!({"type":"message_start","message":user}));
                emit(json!({"type":"message_end","message":user}));
                match text {
                    text if text.starts_with("inspect-attachments")
                        || text.starts_with("/compact\n\n<context>") =>
                    {
                        finish(
                            &json!({"message":text,"images":request["images"]}).to_string(),
                            false,
                        );
                        active = false;
                    }
                    "hang" => {}
                    "structured-batch" => {
                        batch = true;
                        pending = true;
                        emit(
                            json!({"type":"tool_execution_start","toolCallId":"batch-ask","toolName":"ask_user_question","args":{"questions":[{"question":"Pick","header":"H","options":[{"label":"A","description":"Alpha"}]}]}}),
                        );
                        for n in 0..9 {
                            emit(
                                json!({"type":"extension_ui_request","id":format!("select-{n}"),"method":"select","title":"[H] Pick","options":["1. A — Alpha","2. Type something."]}),
                            );
                        }
                        emit(
                            json!({"type":"extension_ui_request","id":"release","method":"input","title":"Release"}),
                        );
                    }
                    "structured" => {
                        structured = true;
                        pending = true;
                        emit(
                            json!({"type":"tool_execution_start","toolCallId":"ask-1","toolName":"ask_user_question","args":{"questions":"[{\"question\":\"Pick\",\"header\":\"H\",\"options\":\"[{\\\"label\\\":\\\"A\\\",\\\"description\\\":\\\"Alpha\\\"}]\"}]"}}),
                        );
                        emit(
                            json!({"type":"extension_ui_request","id":"dialog-1","method":"select","title":"[H] Pick","options":["1. A — Alpha","2. Type something."]}),
                        );
                    }
                    "hang-reject-abort" => {
                        reject_abort = true;
                    }
                    "question" | "approval" | "approval-expire" => {
                        pending = true;
                        let method = if text == "question" {
                            "input"
                        } else {
                            "confirm"
                        };
                        emit(
                            json!({"type":"extension_ui_request", "id":"dialog-1", "method":method, "title":if text == "question" {"Choose a color"} else {"Approve action?"}, "message":"Please respond", "timeout":if text == "approval-expire" {-1} else {0}}),
                        );
                    }
                    "usage" => {
                        usage_case = true;
                        emit(
                            json!({"type":"message_update","usage":{"totalTokens":80,"input":50,"cacheRead":10,"cacheWrite":5,"output":15},"assistantMessageEvent":{"type":"text_delta","delta":"hello"}}),
                        );
                        emit(
                            json!({"type":"message_update","usage":{"totalTokens":80,"input":50,"cacheRead":10,"cacheWrite":5,"output":15}}),
                        );
                        finish("done", false);
                        active = false;
                    }
                    "high-usage" => {
                        high_usage_case = true;
                        emit(
                            json!({"type":"message_update","usage":{"totalTokens":900,"input":700,"cacheRead":100,"cacheWrite":0,"output":100},"assistantMessageEvent":{"type":"text_delta","delta":"nearly full"}}),
                        );
                        finish("done", false);
                        active = false;
                    }
                    "bad-usage" => {
                        usage_case = false;
                        emit(
                            json!({"type":"message_update","usage":{"totalTokens":"bad","input":{}},"assistantMessageEvent":{"type":"text_delta","delta":"ok"}}),
                        );
                        finish("done", false);
                        active = false;
                    }
                    "stream-kinds" => {
                        emit(json!({"type":"message_start","message":{"role":"assistant"}}));
                        emit(
                            json!({"type":"message_update","assistantMessageEvent":{"type":"text_start","contentIndex":0}}),
                        );
                        emit(
                            json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"think "}}),
                        );
                        emit(
                            json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"more"}}),
                        );
                        emit(
                            json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_end","contentIndex":0,"thinking":"think more"}}),
                        );
                        emit(
                            json!({"type":"tool_execution_start","toolCallId":"cmd-1","toolName":"bash","args":{"command":"echo"}}),
                        );
                        emit(
                            json!({"type":"tool_execution_update","toolCallId":"cmd-1","toolName":"bash","partialResult":{"content":[{"type":"text","text":"hé"}]}}),
                        );
                        emit(
                            json!({"type":"tool_execution_update","toolCallId":"cmd-1","toolName":"bash","partialResult":{"content":[{"type":"text","text":"héllo"}]}}),
                        );
                        emit(
                            json!({"type":"tool_execution_update","toolCallId":"cmd-1","toolName":"bash","partialResult":{"content":[{"type":"text","text":"éx"}],"details":{"truncation":{"totalBytes":8}}}}),
                        );
                        emit(
                            json!({"type":"tool_execution_update","toolCallId":"cmd-1","toolName":"bash","partialResult":{"content":[{"type":"text","text":"héllo"}]}}),
                        );
                        emit(
                            json!({"type":"tool_execution_end","toolCallId":"cmd-1","toolName":"bash","result":{"content":[{"type":"text","text":"héllo"}]}}),
                        );
                        finish("done", false);
                        active = false;
                    }
                    "tool" => {
                        emit(
                            json!({"type":"tool_execution_start", "toolCallId":"tool-1", "toolName":"read", "args":{"path":"example.txt"}}),
                        );
                        emit(
                            json!({"type":"tool_execution_end", "toolCallId":"tool-1", "toolName":"read", "result":{"content":[{"type":"text", "text":"file contents"}]}, "isError":false}),
                        );
                        finish("tool complete", false);
                        active = false;
                    }
                    "async-subagent" => {
                        emit(
                            json!({"type":"tool_execution_start","toolCallId":"sub-1","toolName":"subagent","args":{}}),
                        );
                        emit(
                            json!({"type":"tool_execution_end","toolCallId":"sub-1","toolName":"subagent","result":{"details":{"results":[],"asyncId":"run-1"}},"isError":false}),
                        );
                        finish("spawned", false);
                        active = false;
                        background = "subagent";
                    }
                    "background-dialog" => {
                        finish("done", false);
                        active = false;
                        background = "dialog";
                    }
                    "background-wake" => {
                        finish("done", false);
                        active = false;
                        background = "wake";
                    }
                    "background-wake-drop" => {
                        finish("done", false);
                        active = false;
                        background = "wake-drop";
                    }
                    "verify-background-answer" => {
                        finish(&format!("background answer: {background_answer}"), false);
                        active = false;
                    }
                    "inspect-launch" => {
                        let extension = args
                            .windows(2)
                            .find(|w| w[0] == "--extension" || w[0] == "-e")
                            .map(|w| &w[1]);
                        let good = std::env::var("GOAT_MCP_URL").ok().as_deref()
                            == Some("http://127.0.0.1:9/mcp")
                            && std::env::var("GOAT_MCP_BEARER_TOKEN").ok().as_deref()
                                == Some("test-token")
                            && extension.is_some_and(|path| {
                                std::fs::read_to_string(path).is_ok_and(|source| {
                                    source.contains("GOAT_MCP_BEARER_TOKEN")
                                        && source.contains("registerTool")
                                })
                            });
                        finish(if good { "launch-ok" } else { "launch-invalid" }, false);
                        active = false;
                    }
                    "inspect-omo" => {
                        let good = std::env::var("SENPI_RPC_HOST_IDLE_EXIT_MS").ok().as_deref()
                            == Some("1")
                            && std::env::var("SENPI_RPC_HOST_EMPTY_EXIT_MS")
                                .ok()
                                .as_deref()
                                == Some("1")
                            && std::env::var("GOAT_PI_PROFILE").ok().as_deref() == Some("omo");
                        finish(if good { "omo-ok" } else { "omo-invalid" }, false);
                        active = false;
                    }
                    "inspect-mode" => {
                        finish(
                            &format!(
                                "mode: {}",
                                std::env::var("GOAT_PI_RUNTIME_MODE").unwrap_or_default()
                            ),
                            false,
                        );
                        active = false;
                    }
                    "inspect-subagent-gate" => {
                        let path = std::env::var("GOAT_SUBAGENT_GATE").unwrap_or_default();
                        let value = std::fs::read_to_string(&path).unwrap_or_default();
                        finish(&format!("gate: {path}|{value}"), false);
                        active = false;
                    }
                    "inspect-external-mcp" => {
                        let path =
                            std::env::var("GOAT_EXTERNAL_MCP_SERVERS_FILE").unwrap_or_default();
                        let value = if path.is_empty() {
                            String::new()
                        } else {
                            std::fs::read_to_string(&path).unwrap_or_default()
                        };
                        finish(&format!("extmcp: {path}|{value}"), false);
                        active = false;
                    }
                    "inspect-config" => {
                        finish(
                            &format!("{model_provider}|{model_id}:{thinking}:{tier}"),
                            false,
                        );
                        active = false;
                    }
                    _ => {
                        finish(&format!("echo: {text}"), false);
                        active = false;
                    }
                }
            }
            "extension_ui_response" => {
                if request["id"] == "adopt-gate" {
                    finish("prompt settled", false);
                    active = false;
                    continue;
                }
                if request["id"] == "drop-wake" {
                    std::process::exit(0);
                }
                if request["id"] == "background-1" {
                    background_answer = if request["confirmed"] == true {
                        "true"
                    } else {
                        "false"
                    };
                    continue;
                }
                if request["id"] == "compact-ack" {
                    if let Some(compact) = pending_compact.take() {
                        response(&compact, json!({}));
                    }
                    continue;
                }
                if batch {
                    let id = request["id"].as_str().unwrap_or("");
                    if id.starts_with("select-") {
                        assert_eq!(request["value"], "2. Type something.");
                        continue;
                    }
                    let title = "[H] Pick\n\n1. A — Alpha\n\nEnter custom";
                    match id {
                        "release" => emit(
                            json!({"type":"extension_ui_request","id":"other-placeholder","method":"input","title":title,"placeholder":"not empty"}),
                        ),
                        "other-placeholder" => emit(
                            json!({"type":"extension_ui_request","id":"other-method","method":"editor","title":title,"placeholder":""}),
                        ),
                        "other-method" => emit(
                            json!({"type":"extension_ui_request","id":"missing-placeholder","method":"input","title":title}),
                        ),
                        "missing-placeholder" => emit(
                            json!({"type":"extension_ui_request","id":"follow-0","method":"input","title":title,"placeholder":""}),
                        ),
                        "checkpoint" => {
                            for n in 1..9 {
                                emit(
                                    json!({"type":"extension_ui_request","id":format!("follow-{n}"),"method":"input","title":title,"placeholder":""}),
                                );
                            }
                        }
                        _ if id.starts_with("follow-") => {
                            batch_answers
                                .push(request["value"].as_str().unwrap_or("<missing>").to_owned());
                            if id == "follow-0" {
                                emit(
                                    json!({"type":"extension_ui_request","id":"checkpoint","method":"input","title":"Checkpoint"}),
                                );
                            } else if batch_answers.len() == 9 {
                                finish(&format!("batch: {}", batch_answers.join(",")), false);
                                active = false;
                                pending = false;
                                batch = false;
                            }
                        }
                        _ => panic!("unexpected batch reply {id}"),
                    }
                    continue;
                }
                if structured
                    && request["id"] == "dialog-1"
                    && request["value"] == "2. Type something."
                {
                    emit(
                        json!({"type":"extension_ui_request","id":"custom-1","method":"input","title":"[H] Pick\n\n1. A — Alpha\n\nEnter custom","placeholder":""}),
                    );
                    continue;
                }
                if structured && request["id"] == "custom-1" {
                    structured = false;
                    pending = false;
                    finish(
                        &format!(
                            "custom: {}",
                            request["value"].as_str().unwrap_or("<missing>")
                        ),
                        false,
                    );
                    active = false;
                    continue;
                }
                if pending && request["id"] == "dialog-1" {
                    pending = false;
                    if let Some(prompt) = pending_prompt.take() {
                        response(&prompt, json!({}));
                    }
                    let answer = request
                        .get("value")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            request
                                .get("confirmed")
                                .map(Value::to_string)
                                .unwrap_or_else(|| "cancelled".into())
                        });
                    finish(&format!("answer: {answer}"), false);
                    active = false;
                }
            }
            "abort" => {
                if reject_abort {
                    reject_abort = false;
                    emit(
                        json!({"type":"response","id":request["id"],"command":"abort","success":false,"error":"abort refused"}),
                    );
                    finish("still running", false);
                    active = false;
                    continue;
                }
                response(&request, json!({}));
                if active {
                    finish("", true);
                    active = false;
                    pending = false;
                }
            }
            _ => emit(
                json!({"type":"response", "id":request["id"], "command":kind, "success":false, "error":"unsupported fake command"}),
            ),
        }
    }
}
