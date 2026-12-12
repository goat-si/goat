//! Row ids: deterministic, and distinct for distinct sources. Each part escapes `%` and `:` (`%25`, `%3A`), and an
//! optional part is tagged (`-` for none, `=` before a value), so no two keys share an id.

use crate::scope::ItemKey;

fn push_part(out: &mut String, part: &str) {
    for c in part.chars() {
        match c {
            '%' => out.push_str("%25"),
            ':' => out.push_str("%3A"),
            c => out.push(c),
        }
    }
}

fn push_opt(out: &mut String, part: Option<&str>) {
    match part {
        None => out.push('-'),
        Some(part) => {
            out.push('=');
            push_part(out, part);
        }
    }
}

/// `live:<source thread>:<run>:<item>`: the row of a streamed reply no listed row binds
/// ([super::ProjectorOptions::show_unlisted_replies]). The run is part of the key, as in [ItemKey]: an item id reused by a
/// later run is another row.
pub fn live_row_id(item: &ItemKey) -> String {
    let mut out = String::from("live:");
    push_part(&mut out, &item.source_thread);
    out.push(':');
    push_opt(&mut out, item.run_id.as_deref());
    out.push(':');
    push_part(&mut out, &item.item_id);
    out
}

/// `row:<key>`: a caller-named row (separators, statuses, anything not backed by a streamed item).
pub fn named_row_id(key: &str) -> String {
    let mut out = String::from("row:");
    push_part(&mut out, key);
    out
}

/// `child:<child list>:<node>:<thread>`: a child card listed under one parent. The list is part of the id, so a card
/// that moves to another parent is removed and inserted as another row (never a duplicate id within a batch).
pub fn child_row_id(child_list: &str, node_id: Option<&str>, thread_id: &str) -> String {
    let mut out = String::from("child:");
    push_part(&mut out, child_list);
    out.push(':');
    push_opt(&mut out, node_id);
    out.push(':');
    push_part(&mut out, thread_id);
    out
}

/// `follow:<bot>:<environment>:<thread>:<task>`: one followed-thread row of a bot.
pub fn follow_row_id(bot_id: &str, environment_id: &str, thread_id: &str, task_id: &str) -> String {
    let mut out = String::from("follow:");
    for (i, part) in [bot_id, environment_id, thread_id, task_id]
        .iter()
        .enumerate()
    {
        if i > 0 {
            out.push(':');
        }
        push_part(&mut out, part);
    }
    out
}
