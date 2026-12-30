//! JSON in the feed contract's shape (camelCase field names, optional fields left out), so the native view's
//! `applyRowBatch(json)` takes a batch unchanged. Dependency-free: the crate stays plain data and pure functions.

use super::row::{FeedRow, MAX_SAFE_INTEGER, MessageAction, RowBatch, RowBody, RowOp, TextLane};

impl RowBatch {
    /// The batch as contract JSON.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(64);
        out.push_str("{\"fromRevision\":");
        out.push_str(&self.from_revision.to_string());
        out.push_str(",\"revision\":");
        out.push_str(&self.revision.to_string());
        out.push_str(",\"ops\":[");
        for (i, op) in self.ops.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            write_op(&mut out, op);
        }
        out.push_str("],\"hasMore\":");
        out.push_str(if self.has_more { "true" } else { "false" });
        out.push('}');
        out
    }
}

impl RowOp {
    /// The op as contract JSON.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_op(&mut out, self);
        out
    }
}

impl FeedRow {
    /// The row as contract JSON.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_row(&mut out, self);
        out
    }
}

/// Appends `text` as a JSON string literal.
pub(crate) fn write_str(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Obj<'a> {
    out: &'a mut String,
    first: bool,
}

impl<'a> Obj<'a> {
    fn new(out: &'a mut String) -> Self {
        out.push('{');
        Self { out, first: true }
    }

    fn key(&mut self, key: &str) -> &mut String {
        if !self.first {
            self.out.push(',');
        }
        self.first = false;
        write_str(self.out, key);
        self.out.push(':');
        self.out
    }

    fn str(&mut self, key: &str, value: &str) {
        write_str(self.key(key), value);
    }

    fn opt_str(&mut self, key: &str, value: &Option<String>) {
        if let Some(value) = value {
            self.str(key, value);
        }
    }

    fn num(&mut self, key: &str, value: u64) {
        let s = value.to_string();
        self.key(key).push_str(&s);
    }

    fn f64_num(&mut self, key: &str, value: f64) {
        let out = self.key(key);
        if value.is_finite()
            && value >= 0.0
            && value.fract() == 0.0
            && value <= MAX_SAFE_INTEGER as f64
        {
            out.push_str(&(value as u64).to_string());
        } else {
            out.push_str(&value.to_string());
        }
    }

    fn opt_actions(&mut self, key: &str, actions: &Option<Vec<MessageAction>>) {
        let Some(actions) = actions else { return };
        let out = self.key(key);
        out.push('[');
        for (i, action) in actions.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let mut it = Obj::new(out);
            it.str("id", &action.id);
            it.str("label", &action.label);
            it.opt_str("symbol", &action.symbol);
            it.end();
        }
        out.push(']');
    }

    fn opt_bool(&mut self, key: &str, value: Option<bool>) {
        if let Some(value) = value {
            self.key(key).push_str(if value { "true" } else { "false" });
        }
    }

    fn strs<'s>(&mut self, key: &str, values: impl IntoIterator<Item = &'s str>) {
        let out = self.key(key);
        out.push('[');
        for (i, value) in values.into_iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            write_str(out, value);
        }
        out.push(']');
    }

    fn lane(&mut self, key: &str, lane: &Option<TextLane>) {
        if let Some(lane) = lane {
            let out = self.key(key);
            let mut obj = Obj::new(out);
            obj.num("base", lane.base);
            obj.str("value", &lane.value);
            obj.end();
        }
    }

    fn rows(&mut self, key: &str, rows: &[FeedRow]) {
        let out = self.key(key);
        out.push('[');
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            write_row(out, row);
        }
        out.push(']');
    }

    fn end(self) {
        self.out.push('}');
    }
}

fn write_row(out: &mut String, row: &FeedRow) {
    let mut o = Obj::new(out);
    o.str("id", &row.id);
    o.str("kind", row.kind().as_wire());
    match &row.body {
        RowBody::User {
            pending,
            timestamp,
            meta,
            actions,
        } => {
            o.opt_bool("pending", *pending);
            o.opt_str("timestamp", timestamp);
            o.opt_str("meta", meta);
            o.opt_actions("actions", actions);
        }
        RowBody::Assistant {
            streaming,
            model,
            meta,
            actions,
        } => {
            o.opt_bool("streaming", *streaming);
            o.opt_str("model", model);
            o.opt_str("meta", meta);
            o.opt_actions("actions", actions);
        }
        RowBody::Reasoning { collapsed, label } => {
            o.opt_bool("collapsed", *collapsed);
            o.opt_str("label", label);
        }
        RowBody::Tool {
            title,
            status,
            summary,
            collapsed,
            finished,
        } => {
            o.str("title", title);
            o.str("status", status.as_wire());
            o.opt_str("summary", summary);
            o.opt_bool("collapsed", *collapsed);
            o.opt_bool("finished", *finished);
        }
        RowBody::Diff {
            path,
            additions,
            deletions,
            turn_id,
        } => {
            o.str("path", path);
            o.num("additions", *additions);
            o.num("deletions", *deletions);
            o.opt_str("turnId", turn_id);
        }
        RowBody::Plan { title, items } => {
            o.str("title", title);
            let out = o.key("items");
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let mut it = Obj::new(out);
                it.str("text", &item.text);
                it.str("state", item.state.as_wire());
                it.end();
            }
            out.push(']');
        }
        RowBody::Approval {
            request_id,
            title,
            detail,
            command,
            decisions,
            labels,
            resolved,
        } => {
            o.str("requestId", request_id);
            o.str("title", title);
            o.opt_str("detail", detail);
            o.opt_str("command", command);
            o.strs("decisions", decisions.iter().map(|d| d.as_wire()));
            o.strs("labels", labels.iter().map(String::as_str));
            o.opt_bool("resolved", *resolved);
        }
        RowBody::Subagent {
            thread_id,
            title,
            status,
            detail,
            can_steer,
            steer_label,
        } => {
            o.str("threadId", thread_id);
            o.str("title", title);
            o.str("status", status.as_wire());
            o.opt_str("detail", detail);
            o.opt_bool("canSteer", *can_steer);
            o.opt_str("steerLabel", steer_label);
        }
        RowBody::Artifact {
            artifact_id,
            title,
            subtitle,
            template_id,
            template_label,
        } => {
            o.str("artifactId", artifact_id);
            o.str("title", title);
            o.opt_str("subtitle", subtitle);
            o.opt_str("templateId", template_id);
            o.opt_str("templateLabel", template_label);
        }
        RowBody::Media { items } => {
            let out = o.key("items");
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let mut it = Obj::new(out);
                it.str("id", &item.id);
                it.str("kind", item.kind.as_wire());
                it.str("label", &item.label);
                it.end();
            }
            out.push(']');
        }
        RowBody::Status { tone } => o.str("tone", tone.as_wire()),
        RowBody::Separator { label } => o.str("label", label),
        RowBody::BotActivity {
            thread_id,
            title,
            status,
            machine,
            detail,
        } => {
            o.str("threadId", thread_id);
            o.str("title", title);
            o.str("status", status.as_wire());
            o.opt_str("machine", machine);
            o.opt_str("detail", detail);
        }
        RowBody::HtmlRender {
            uri,
            title,
            height,
            preload_script,
            theme_script,
            restore_label,
        } => {
            o.str("uri", uri);
            o.str("title", title);
            o.f64_num("height", *height);
            o.opt_str("preloadScript", preload_script);
            o.opt_str("themeScript", theme_script);
            o.opt_str("restoreLabel", restore_label);
        }
        RowBody::McpApp {
            title,
            app_uri,
            document,
            frame_domains,
            height,
            restore_label,
        } => {
            o.str("title", title);
            o.str("appUri", app_uri);
            o.str("document", document);
            o.strs("frameDomains", frame_domains.iter().map(String::as_str));
            o.f64_num("height", *height);
            o.opt_str("restoreLabel", restore_label);
        }
    }
    o.lane("text", &row.text);
    o.lane("output", &row.output);
    o.end();
}

fn write_op(out: &mut String, op: &RowOp) {
    let mut o = Obj::new(out);
    o.str("op", op.name());
    match op {
        RowOp::Insert { after_id, rows } => {
            match after_id {
                Some(id) => o.str("afterId", id),
                None => o.key("afterId").push_str("null"),
            }
            o.rows("rows", rows);
        }
        RowOp::AppendText {
            id,
            lane,
            offset,
            text,
            base,
        } => {
            o.str("id", id);
            o.str("lane", lane.as_wire());
            o.num("offset", *offset);
            o.str("text", text);
            o.num("base", *base);
        }
        RowOp::ReplaceText {
            id,
            lane,
            base,
            text,
        } => {
            o.str("id", id);
            o.str("lane", lane.as_wire());
            o.num("base", *base);
            o.str("text", text);
        }
        RowOp::UpdateItem { row } => {
            let out = o.key("row");
            write_row(out, row);
        }
        RowOp::Remove { ids } => o.strs("ids", ids.iter().map(String::as_str)),
        RowOp::ResetWindow { rows } => o.rows("rows", rows),
    }
    o.end();
}
