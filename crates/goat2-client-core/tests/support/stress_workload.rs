//! A Rust port of the Part 12 stress workload (`apps/mobile/src/perf/stressWorkload.ts`): the same seed gives the same
//! transcript, children, chunks and events, proven by its pinned fingerprint. Chunk texts are UTF-16 units, as in
//! JavaScript: one chunk ends inside a surrogate pair on purpose.

#![allow(dead_code)] // discipline-allow: suppression-reason each test binary uses a different subset of these helpers

pub const THREAD_LINES: usize = 28_000;
pub const CHILDREN: usize = 47;
pub const ACTIVE_CHILDREN: usize = 20;
pub const TOOL_OPS: usize = 15;
pub const STREAM_CHUNKS: usize = 100;
pub const FOLLOWED_THREADS: usize = 6;
pub const DEFAULT_SEED: u32 = 0x5eed_0012;
/// `PINNED_FINGERPRINT` in `stressWorkload.test.ts`.
pub const PINNED_FINGERPRINT: &str = "004178b7";

const KOREAN: [&str; 10] = [
    "안녕하세요",
    "스레드",
    "에이전트",
    "빌드",
    "테스트",
    "검토",
    "완료",
    "진행 중",
    "한국어",
    "줄바꿈",
];
const ENGLISH: [&str; 10] = [
    "thread", "agent", "build", "review", "stream", "frame", "budget", "child", "tool", "replay",
];
const EMOJI: [&str; 7] = [
    "\u{1F680}",
    "\u{2705}",
    "\u{1F525}",
    "\u{1F410}",
    "\u{1F4A1}",
    "\u{26A0}\u{FE0F}",
    "\u{1F389}",
];
const CHILD_STATUSES: [&str; 3] = ["completed", "failed", "stopped"];
const ACTIVE_STATUSES: [&str; 2] = ["running", "waiting"];

/// (case, sequence, UTF-16 index the chunk ends at).
const SPLIT_SEQUENCES: [(&str, &str, usize); 10] = [
    ("surrogate-pair", "\u{1F600}", 1),
    (
        "zwj-sequence",
        "\u{1F469}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}",
        3,
    ),
    ("regional-indicator", "\u{1F1F0}\u{1F1F7}", 2),
    ("skin-tone", "\u{1F44D}\u{1F3FD}", 2),
    ("variation-selector", "\u{2764}\u{FE0F}", 1),
    ("hangul-jamo", "\u{1112}\u{1161}\u{11AB}", 1),
    ("combining-mark", "e\u{0301}", 1),
    ("crlf", "\r\n", 1),
    (
        "tag-sequence",
        "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
        4,
    ),
    ("keycap", "1\u{FE0F}\u{20E3}", 2),
];

fn inline_sequences() -> Vec<&'static str> {
    SPLIT_SEQUENCES
        .iter()
        .filter(|(c, _, _)| *c != "crlf")
        .map(|(_, v, _)| *v)
        .collect()
}

/// mulberry32.
pub struct Random(u32);

impl Random {
    pub fn new(seed: u32) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() * n as f64).floor() as usize
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        let i = self.below(items.len());
        items[i]
    }
}

fn words(r: &mut Random, count: usize) -> String {
    let mut out = Vec::new();
    for _ in 0..count {
        let korean = r.next() < 0.5;
        out.push(if korean {
            r.pick(&KOREAN)
        } else {
            r.pick(&ENGLISH)
        });
    }
    out.join(" ")
}

fn transcript_line(r: &mut Random, n: usize) -> String {
    let roll = r.next();
    if roll < 0.08 {
        return String::new();
    }
    if roll < 0.3 {
        let w = r.pick(&ENGLISH);
        return format!("    const value{n} = compute(\"{w}\", {n});");
    }
    if roll < 0.45 {
        let w = words(r, 4);
        return format!("- {w} {}", r.pick(&EMOJI));
    }
    if roll < 0.5 {
        let w = words(r, 40);
        return format!("{w} {}", r.pick(&inline_sequences()));
    }
    if roll < 0.6 {
        let e = r.pick(&EMOJI);
        let s = r.pick(&inline_sequences());
        return format!("{e} {s} {}", words(r, 3));
    }
    let n = 6 + r.below(10);
    words(r, n)
}

#[derive(Clone, Debug)]
pub struct Message {
    pub id: String,
    pub user: bool,
    pub text: String,
    pub line_count: usize,
}

#[derive(Clone, Debug)]
pub struct Child {
    pub id: String,
    pub parent_thread_id: String,
    pub title: String,
    pub status: &'static str,
    pub active: bool,
}

#[derive(Clone, Debug)]
pub enum Event {
    ChildTick {
        child_id: String,
        status: &'static str,
        excerpt: String,
    },
    ToolStart {
        tool_id: String,
        name: &'static str,
        title: String,
    },
    ToolProgress {
        tool_id: String,
        output: String,
    },
    ToolFinish {
        tool_id: String,
        ok: bool,
    },
    StreamChunk {
        message_id: String,
        index: usize,
        utf16_offset: usize,
        text: Vec<u16>,
        splits: Option<&'static str>,
    },
    BotFollowed {
        bot_id: String,
        thread_id: String,
        status: &'static str,
        excerpt: String,
    },
}

#[derive(Clone, Debug)]
pub struct Sequenced {
    pub at_ms: u64,
    pub seq: usize,
    pub event: Event,
}

pub struct Workload {
    pub seed: u32,
    pub thread_id: String,
    pub bot_id: String,
    pub transcript: Vec<Message>,
    pub children: Vec<Child>,
    pub followed_thread_ids: Vec<String>,
    pub stream_message_id: String,
    pub streamed_text: Vec<u16>,
    pub events: Vec<Sequenced>,
}

fn stream_chunks(r: &mut Random) -> Vec<(Vec<u16>, Option<&'static str>)> {
    let mut chunks = Vec::new();
    let mut carry: Vec<u16> = Vec::new();
    let mut case_index = 0;
    for index in 0..STREAM_CHUNKS {
        let last = index == STREAM_CHUNKS - 1;
        let mut text: Vec<u16> = std::mem::take(&mut carry);
        if index == 50 {
            text.extend("\n\n".encode_utf16());
        } else {
            let n = 1 + r.below(4);
            text.extend(format!("{} ", words(r, n)).encode_utf16());
        }
        let mut splits = None;
        if !last && index % 7 == 3 {
            let (case, value, at) = SPLIT_SEQUENCES[case_index % SPLIT_SEQUENCES.len()];
            let units: Vec<u16> = value.encode_utf16().collect();
            text.extend_from_slice(&units[..at]);
            carry = units[at..].to_vec();
            splits = Some(case);
            case_index += 1;
        } else if r.next() < 0.2 {
            text.push(u16::from(b'\n'));
        }
        chunks.push((text, splits));
    }
    chunks
}

pub fn create(seed: u32) -> Workload {
    let mut r = Random::new(seed);
    let thread_id = "stress-coordinator".to_owned();
    let bot_id = "stress-goat-bot".to_owned();
    let stream_message_id = "stress-streamed-reply".to_owned();
    let mut transcript = Vec::new();
    let mut left = THREAD_LINES;
    let mut line_number = 0;
    while left > 0 {
        let user = transcript.len() % 2 == 0;
        let wanted = if user {
            2 + r.below(6)
        } else {
            40 + r.below(120)
        };
        let line_count = wanted.min(left);
        let mut lines = Vec::new();
        for _ in 0..line_count {
            lines.push(transcript_line(&mut r, line_number));
            line_number += 1;
        }
        transcript.push(Message {
            id: format!("stress-message-{}", transcript.len()),
            user,
            text: lines.join("\n"),
            line_count,
        });
        left -= line_count;
    }
    let mut children = Vec::new();
    for index in 0..CHILDREN {
        let active = index < ACTIVE_CHILDREN;
        let w = words(&mut r, 3);
        let title = format!("{w} {} #{index}", r.pick(&EMOJI));
        let status = if active {
            r.pick(&ACTIVE_STATUSES)
        } else {
            r.pick(&CHILD_STATUSES)
        };
        children.push(Child {
            id: format!("stress-child-{index:02}"),
            parent_thread_id: thread_id.clone(),
            title,
            status,
            active,
        });
    }
    let active: Vec<Child> = children.iter().filter(|c| c.active).cloned().collect();
    let mut followed_thread_ids = vec![thread_id.clone()];
    followed_thread_ids.extend(
        active
            .iter()
            .take(FOLLOWED_THREADS - 1)
            .map(|c| c.id.clone()),
    );
    let mut events: Vec<(u64, Event)> = Vec::new();
    let mut offset = 0;
    let chunks = stream_chunks(&mut r);
    for (index, (text, splits)) in chunks.into_iter().enumerate() {
        let at = 200 + index as u64 * 24 + r.below(8) as u64;
        let len = text.len();
        events.push((
            at,
            Event::StreamChunk {
                message_id: stream_message_id.clone(),
                index,
                utf16_offset: offset,
                text,
                splits,
            },
        ));
        offset += len;
    }
    let stream_end = 200 + STREAM_CHUNKS as u64 * 24;
    for (child_index, child) in active.iter().enumerate() {
        let mut at = 100 + child_index as u64 * 11;
        while at < stream_end {
            let excerpt = words(&mut r, 5);
            events.push((
                at,
                Event::ChildTick {
                    child_id: child.id.clone(),
                    status: child.status,
                    excerpt,
                },
            ));
            at += 230 + r.below(40) as u64;
        }
    }
    for index in 0..TOOL_OPS {
        let tool_id = format!("stress-tool-{index:02}");
        let start = 150 + index as u64 * 150;
        let name = r.pick(&["shell", "edit", "read", "search"]);
        let title = words(&mut r, 3);
        events.push((
            start,
            Event::ToolStart {
                tool_id: tool_id.clone(),
                name,
                title,
            },
        ));
        let output = words(&mut r, 8);
        events.push((
            start + 40,
            Event::ToolProgress {
                tool_id: tool_id.clone(),
                output,
            },
        ));
        let w = words(&mut r, 4);
        let output = format!("{w} {}", r.pick(&EMOJI));
        events.push((
            start + 90,
            Event::ToolProgress {
                tool_id: tool_id.clone(),
                output,
            },
        ));
        events.push((
            start + 130,
            Event::ToolFinish {
                tool_id,
                ok: index % 5 != 4,
            },
        ));
    }
    for (follow_index, followed) in followed_thread_ids.iter().enumerate() {
        let status = children
            .iter()
            .find(|c| &c.id == followed)
            .map_or("running", |c| c.status);
        let mut at = 250 + follow_index as u64 * 37;
        while at < stream_end {
            let excerpt = words(&mut r, 6);
            events.push((
                at,
                Event::BotFollowed {
                    bot_id: bot_id.clone(),
                    thread_id: followed.clone(),
                    status,
                    excerpt,
                },
            ));
            at += 480 + r.below(60) as u64;
        }
    }
    let mut ordered: Vec<(usize, (u64, Event))> = events.into_iter().enumerate().collect();
    ordered.sort_by(|a, b| a.1.0.cmp(&b.1.0).then(a.0.cmp(&b.0)));
    let events: Vec<Sequenced> = ordered
        .into_iter()
        .enumerate()
        .map(|(seq, (_, (at_ms, event)))| Sequenced { at_ms, seq, event })
        .collect();
    let mut streamed_text = Vec::new();
    for e in &events {
        if let Event::StreamChunk { text, .. } = &e.event {
            streamed_text.extend_from_slice(text);
        }
    }
    Workload {
        seed,
        thread_id,
        bot_id,
        transcript,
        children,
        followed_thread_ids,
        stream_message_id,
        streamed_text,
        events,
    }
}

/// `JSON.stringify` of a string given as UTF-16 units (lone surrogates escaped, as ES2019 does).
fn json_units(out: &mut Vec<u16>, units: &[u16]) {
    out.push(u16::from(b'"'));
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        let esc = |s: &str, out: &mut Vec<u16>| out.extend(s.encode_utf16());
        match u {
            0x22 => esc("\\\"", out),
            0x5c => esc("\\\\", out),
            0x08 => esc("\\b", out),
            0x0c => esc("\\f", out),
            0x0a => esc("\\n", out),
            0x0d => esc("\\r", out),
            0x09 => esc("\\t", out),
            u if u < 0x20 => esc(&format!("\\u{u:04x}"), out),
            0xd800..=0xdbff if i + 1 < units.len() && (0xdc00..=0xdfff).contains(&units[i + 1]) => {
                out.push(u);
                out.push(units[i + 1]);
                i += 1;
            }
            0xd800..=0xdfff => esc(&format!("\\u{u:04x}"), out),
            u => out.push(u),
        }
        i += 1;
    }
    out.push(u16::from(b'"'));
}

struct Obj(Vec<u16>, bool);
impl Obj {
    fn new() -> Self {
        Self(vec![u16::from(b'{')], true)
    }
    fn key(&mut self, k: &str) {
        if !self.1 {
            self.0.push(u16::from(b','));
        }
        self.1 = false;
        json_units(&mut self.0, &k.encode_utf16().collect::<Vec<_>>());
        self.0.push(u16::from(b':'));
    }
    fn s(mut self, k: &str, v: &str) -> Self {
        self.key(k);
        json_units(&mut self.0, &v.encode_utf16().collect::<Vec<_>>());
        self
    }
    fn u(mut self, k: &str, v: &[u16]) -> Self {
        self.key(k);
        json_units(&mut self.0, v);
        self
    }
    fn raw(mut self, k: &str, v: &str) -> Self {
        self.key(k);
        self.0.extend(v.encode_utf16());
        self
    }
    fn end(mut self) -> Vec<u16> {
        self.0.push(u16::from(b'}'));
        self.0
    }
}

fn event_json(e: &Sequenced) -> Vec<u16> {
    let at = e.at_ms.to_string();
    let seq = e.seq.to_string();
    let o = match &e.event {
        Event::ChildTick {
            child_id,
            status,
            excerpt,
        } => Obj::new()
            .s("kind", "child.tick")
            .raw("atMs", &at)
            .s("childId", child_id)
            .s("status", status)
            .s("excerpt", excerpt),
        Event::ToolStart {
            tool_id,
            name,
            title,
        } => Obj::new()
            .s("kind", "tool.start")
            .raw("atMs", &at)
            .s("toolId", tool_id)
            .s("name", name)
            .s("title", title),
        Event::ToolProgress { tool_id, output } => Obj::new()
            .s("kind", "tool.progress")
            .raw("atMs", &at)
            .s("toolId", tool_id)
            .s("output", output),
        Event::ToolFinish { tool_id, ok } => Obj::new()
            .s("kind", "tool.finish")
            .raw("atMs", &at)
            .s("toolId", tool_id)
            .raw("ok", if *ok { "true" } else { "false" }),
        Event::StreamChunk {
            message_id,
            index,
            utf16_offset,
            text,
            splits,
        } => {
            let o = Obj::new()
                .s("kind", "stream.chunk")
                .raw("atMs", &at)
                .s("messageId", message_id)
                .raw("index", &index.to_string())
                .raw("utf16Offset", &utf16_offset.to_string())
                .u("text", text);
            match splits {
                Some(s) => o.s("splits", s),
                None => o.raw("splits", "null"),
            }
        }
        Event::BotFollowed {
            bot_id,
            thread_id,
            status,
            excerpt,
        } => Obj::new()
            .s("kind", "bot.followedThread")
            .raw("atMs", &at)
            .s("botId", bot_id)
            .s("threadId", thread_id)
            .s("status", status)
            .s("excerpt", excerpt),
    };
    o.raw("seq", &seq).end()
}

fn child_json(c: &Child) -> Vec<u16> {
    Obj::new()
        .s("id", &c.id)
        .s("parentThreadId", &c.parent_thread_id)
        .s("title", &c.title)
        .s("status", c.status)
        .raw("active", if c.active { "true" } else { "false" })
        .end()
}

/// 32-bit FNV-1a over UTF-16 units, as 8 hex digits (`fnv1aHex`).
pub fn fnv1a_hex(parts: impl IntoIterator<Item = Vec<u16>>) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for part in parts {
        for unit in part {
            hash ^= u32::from(unit);
            hash = hash.wrapping_mul(0x0100_0193);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// `stressWorkloadFingerprint`.
pub fn fingerprint(w: &Workload) -> String {
    let mut parts: Vec<Vec<u16>> = vec![w.seed.to_string().encode_utf16().collect()];
    parts.extend(w.transcript.iter().map(|m| m.text.encode_utf16().collect()));
    parts.extend(w.children.iter().map(child_json));
    parts.extend(w.events.iter().map(event_json));
    fnv1a_hex(parts)
}
