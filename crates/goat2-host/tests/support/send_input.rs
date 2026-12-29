use goat2_contracts::{ClientFrame, InputMode, ThreadId};

pub fn send_input(
    id: &ThreadId,
    req: &str,
    key: &str,
    text: impl Into<String>,
    mode: InputMode,
) -> ClientFrame {
    ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: req.into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: text.into(),
        mode,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    }
}
