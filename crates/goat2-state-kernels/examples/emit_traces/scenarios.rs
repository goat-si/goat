//! Fixed runs of the real kernels, one JSON line per step: `{"kernel","step","action","args","out","post"}`.
//!
//! `out` and `post` come from the kernel, never from this file. Every number is small, because TLC integers have 32 bits.
//! No clock, randomness or map order is involved, so the same build always writes the same bytes.
use goat2_state_kernels::{
    hub_lease::{Ask, HubLease, LeaseRefusal, Outcome, Waited},
    pen_liveness_preimage::{LivenessClock, Takeover, Tick, UplinkSlot},
    replay_ring::{PushRefusal, ReplayRing, ResetReason},
    worktree_path_guard::{
        PathRefusal, Segment, check_relative, classify_segment, managed_location,
    },
    ws_z1_codec::{
        DecodeBudget, DecodeError, FRAME_CAP, HEADER_LEN, Mode, Tag, encode_header, outbound_tag,
        parse_header,
    },
};

pub fn all() -> [(&'static str, String); 5] {
    [
        ("pen_liveness_preimage", pen()),
        ("hub_lease", hub()),
        ("worktree_path_guard", path()),
        ("ws_z1_codec", codec()),
        ("replay_ring", ring()),
    ]
}

struct Trace {
    kernel: &'static str,
    step: usize,
    text: String,
}

impl Trace {
    fn new(kernel: &'static str) -> Self {
        Self {
            kernel,
            step: 0,
            text: String::new(),
        }
    }

    fn line(&mut self, action: &str, args: &str, out: &str, post: &str) {
        self.text += &format!(
            "{{\"kernel\":\"{}\",\"step\":{},\"action\":\"{action}\",\"args\":{args},\"out\":\"{out}\",\"post\":{post}}}\n",
            self.kernel, self.step
        );
        self.step += 1;
    }
}

/// JSON text for the plain strings used here (no control characters).
fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn list<T>(items: impl IntoIterator<Item = T>, show: impl Fn(T) -> String) -> String {
    let items: Vec<String> = items.into_iter().map(show).collect();
    format!("[{}]", items.join(","))
}

struct Pen {
    trace: Trace,
    clock: LivenessClock,
    slot: UplinkSlot<&'static str>,
}

impl Pen {
    fn post(&self) -> String {
        let (mono, wall) = self.clock.last_seen_ns();
        format!(
            "{{\"anchored\":{},\"unanswered\":{},\"mono\":{mono},\"wall\":{wall},\"live\":{},\"bound\":\"{}\"}}",
            self.clock.anchored(),
            self.clock.unanswered_ns(),
            self.slot.is_live(),
            self.slot.commitment().copied().unwrap_or_default(),
        )
    }

    fn clocked(&mut self, action: &str, mono: u64, wall: u64) {
        let out = match action {
            "probe" => {
                self.clock.on_probe_sent(mono, wall);
                "ok"
            }
            "pong" => {
                self.clock.on_pong(mono, wall);
                "ok"
            }
            _ => match self.clock.tick(mono, wall) {
                Tick::Alive => "alive",
                Tick::Stalled => "stalled",
                Tick::Dead => "dead",
            },
        };
        let post = self.post();
        self.trace.line(
            action,
            &format!("{{\"mono\":{mono},\"wall\":{wall}}}"),
            out,
            &post,
        );
    }

    fn authenticate(&mut self, presented: Option<&'static str>) {
        let out = match self.slot.authenticate(presented, |a, b| a == b) {
            Ok(Takeover::First) => "first",
            Ok(Takeover::Replaced) => "replaced",
            Err(_) => "refused",
        };
        let args = format!("{{\"presented\":\"{}\"}}", presented.unwrap_or_default());
        let post = self.post();
        self.trace.line("authenticate", &args, out, &post);
    }

    fn release(&mut self) {
        self.slot.release();
        let post = self.post();
        self.trace.line("release", "{}", "ok", &post);
    }
}

fn pen() -> String {
    // Milliseconds stand in for nanoseconds: the kernel only compares and adds.
    let (timeout, stall) = (3_000, 1_000);
    let mut p = Pen {
        trace: Trace::new("pen_liveness_preimage"),
        clock: LivenessClock::new(timeout, stall),
        slot: UplinkSlot::new(),
    };
    let post = p.post();
    p.trace.line(
        "init",
        &format!("{{\"timeout\":{timeout},\"stall\":{stall}}}"),
        "ok",
        &post,
    );
    p.clocked("tick", 500, 500);
    p.clocked("probe", 1_000, 1_000);
    p.clocked("tick", 1_500, 1_500);
    p.clocked("probe", 1_600, 1_600);
    p.clocked("pong", 1_700, 1_700);
    p.authenticate(None);
    p.authenticate(Some("c1"));
    p.clocked("probe", 2_000, 2_000);
    p.clocked("tick", 2_500, 2_500);
    // Sleep: the wall clock jumps. Then a pause of exactly the threshold, and a wall clock that steps back.
    p.clocked("tick", 3_000, 13_000);
    p.clocked("tick", 4_000, 14_000);
    p.clocked("tick", 4_500, 9_000);
    p.authenticate(Some("c2"));
    p.authenticate(None);
    p.authenticate(Some("c1"));
    p.clocked("tick", 5_499, 9_999);
    p.clocked("tick", 5_999, 10_499);
    p.clocked("tick", 6_499, 10_999);
    p.clocked("tick", 6_500, 11_000);
    p.release();
    p.authenticate(Some("c2"));
    p.trace.text
}

struct Hub {
    trace: Trace,
    lease: HubLease<&'static str>,
}

#[derive(Clone, Copy)]
struct Asked {
    ttl: u64,
    waited: (u64, u64),
    primary: bool,
    eligible: bool,
    wall_ahead: u64,
}

const ASK: Asked = Asked {
    ttl: 100,
    waited: (0, 0),
    primary: false,
    eligible: true,
    wall_ahead: 0,
};

impl Hub {
    fn post(&self) -> String {
        let clock = self.lease.clock_ms();
        let Some(l) = self.lease.lease() else {
            return format!(
                "{{\"clock\":{clock},\"held\":false,\"holder\":\"\",\"seq\":0,\"fence\":0,\"ttl\":0,\"wait\":0,\"expires\":0,\"handBack\":\"\",\"pending\":\"\",\"pendingSince\":0}}"
            );
        };
        let (pending, since) = l
            .pending
            .as_ref()
            .map_or(("", 0), |p| (p.machine, p.since_wall_ms));
        format!(
            "{{\"clock\":{clock},\"held\":true,\"holder\":\"{}\",\"seq\":{},\"fence\":{},\"ttl\":{},\"wait\":{},\"expires\":{},\"handBack\":\"{}\",\"pending\":\"{pending}\",\"pendingSince\":{since}}}",
            l.holder,
            l.seq,
            l.fence,
            l.ttl_ms,
            l.takeover_wait_ms,
            l.expires_at_ms,
            l.hand_back_to.unwrap_or_default(),
        )
    }

    fn acquire(&mut self, now: u64, fence: u64, machine: &'static str, a: Asked) {
        let wall = now + a.wall_ahead;
        let (waited_fence, waited) = a.waited;
        let out = match self.lease.acquire(
            now,
            fence,
            Ask {
                machine,
                ttl_ms: a.ttl,
                wall_ms: wall,
                waited: (waited_fence > 0).then_some(Waited {
                    fence: waited_fence,
                    ms: waited,
                }),
                eligible: a.eligible,
                primary: a.primary,
            },
        ) {
            Ok(Outcome::Granted) => "granted",
            Ok(Outcome::Renewed) => "renewed",
            Ok(Outcome::Held) => "held",
            Err(LeaseRefusal::Ineligible) => "ineligible",
            Err(LeaseRefusal::BadTtl) => "bad_ttl",
            Err(LeaseRefusal::ClockSkew) => "clock_skew",
            Err(LeaseRefusal::StaleFence) => "stale_fence",
            Err(LeaseRefusal::SequenceExhausted) => "sequence_exhausted",
        };
        let args = format!(
            "{{\"now\":{now},\"fence\":{fence},\"machine\":\"{machine}\",\"ttl\":{},\"wall\":{wall},\"waitedFence\":{waited_fence},\"waited\":{waited},\"primary\":{},\"eligible\":{}}}",
            a.ttl, a.primary, a.eligible
        );
        let post = self.post();
        self.trace.line("acquire", &args, out, &post);
    }

    fn check(&mut self, now: u64, machine: &'static str, fence: u64, margin: u64) {
        let left = self.lease.check(now, &machine, fence, margin, now);
        let args = format!(
            "{{\"now\":{now},\"machine\":\"{machine}\",\"fence\":{fence},\"margin\":{margin},\"wall\":{now},\"left\":{}}}",
            left.unwrap_or_default()
        );
        let post = self.post();
        let out = if left.is_some() { "live" } else { "not_live" };
        self.trace.line("check", &args, out, &post);
    }

    fn term_grace(&mut self, now: u64) {
        self.lease.term_grace(now);
        let post = self.post();
        self.trace
            .line("term_grace", &format!("{{\"now\":{now}}}"), "ok", &post);
    }

    fn set_primary(&mut self, machine: &'static str) {
        self.lease.set_primary(Some(&machine));
        let post = self.post();
        self.trace.line(
            "set_primary",
            &format!("{{\"machine\":\"{machine}\"}}"),
            "ok",
            &post,
        );
    }
}

fn hub() -> String {
    let mut h = Hub {
        trace: Trace::new("hub_lease"),
        lease: HubLease::new(),
    };
    let post = h.post();
    h.trace.line("init", "{}", "ok", &post);
    h.acquire(1_000, 1, "a", ASK);
    h.check(1_000, "a", 1, 10);
    h.acquire(1_010, 2, "b", ASK);
    // The record clock jumps and the holder renews with a shorter time: the wait stays 100.
    h.acquire(1_091, 3, "a", Asked { ttl: 10, ..ASK });
    h.check(1_101, "a", 1, 0);
    h.acquire(1_101, 4, "b", ASK);
    h.acquire(
        1_111,
        5,
        "b",
        Asked {
            waited: (1, 10),
            ..ASK
        },
    );
    // The old holder takes its lapsed lease back, so b's wait is for a lease that is gone.
    h.acquire(1_112, 6, "a", ASK);
    h.acquire(
        1_212,
        7,
        "b",
        Asked {
            waited: (1, 500),
            ..ASK
        },
    );
    h.acquire(
        1_312,
        8,
        "b",
        Asked {
            waited: (6, 100),
            ..ASK
        },
    );
    h.acquire(
        1_320,
        9,
        "p",
        Asked {
            primary: true,
            ..ASK
        },
    );
    h.acquire(1_330, 10, "b", ASK);
    h.acquire(1_412, 11, "b", ASK);
    h.acquire(
        1_412,
        12,
        "p",
        Asked {
            primary: true,
            ..ASK
        },
    );
    h.acquire(
        1_512,
        13,
        "p",
        Asked {
            primary: true,
            waited: (8, 100),
            ..ASK
        },
    );
    h.acquire(
        1_520,
        14,
        "a",
        Asked {
            eligible: false,
            ..ASK
        },
    );
    h.acquire(1_520, 15, "a", Asked { ttl: 0, ..ASK });
    h.acquire(
        1_520,
        16,
        "a",
        Asked {
            wall_ahead: 2_001,
            ..ASK
        },
    );
    h.term_grace(5_000);
    h.check(5_050, "p", 13, 49);
    h.check(5_050, "p", 13, 50);
    h.acquire(
        5_060,
        17,
        "a",
        Asked {
            primary: true,
            ..ASK
        },
    );
    h.set_primary("b");
    h.acquire(5_200, 13, "p", ASK);
    h.trace.text
}

fn path_code(why: PathRefusal) -> &'static str {
    match why {
        PathRefusal::Empty => "empty",
        PathRefusal::Nul => "nul",
        PathRefusal::Backslash => "backslash",
        PathRefusal::HomeRelative => "home_relative",
        PathRefusal::Absolute => "absolute",
        PathRefusal::DrivePrefix => "drive_prefix",
        PathRefusal::Traversal => "traversal",
        PathRefusal::DotsOnly => "dots_only",
        PathRefusal::GitDirectory => "git_directory",
        PathRefusal::NotAbsolute => "not_absolute",
        PathRefusal::FilesystemRoot => "filesystem_root",
        PathRefusal::OutsideRoot => "outside_root",
        PathRefusal::WrongDepth => "wrong_depth",
    }
}

fn path() -> String {
    let mut t = Trace::new("worktree_path_guard");
    t.line("init", "{}", "ok", "{\"names\":0}");
    for raw in [
        "apps/web/dist",
        "./apps//web/./dist/",
        "",
        "./.",
        "../secrets",
        "apps/../../secrets",
        "apps/.. /x",
        "apps/..:x",
        "/etc/passwd",
        "~/x",
        "./C:/x",
        "a\\b",
        ".git/config",
        "apps/.GIT. /x",
        "GIT~1/hooks",
        ".github/workflows",
    ] {
        let kinds = list(raw.split('/'), |s| {
            quoted(match classify_segment(s.as_bytes()) {
                Segment::Skip => "skip",
                Segment::Parent => "parent",
                Segment::DotsOnly => "dots_only",
                Segment::Drive => "drive",
                Segment::Git => "git",
                Segment::Name => "name",
            })
        });
        let lead = match raw.as_bytes().first() {
            Some(b'/') => "absolute",
            Some(b'~') => "home",
            _ => "none",
        };
        let (out, names) = match check_relative(raw) {
            Ok(path) => ("accepted", path.segments().count()),
            Err(why) => (path_code(why), 0),
        };
        let args = format!(
            "{{\"path\":{},\"lead\":\"{lead}\",\"backslash\":{},\"kinds\":{kinds}}}",
            quoted(raw),
            raw.contains('\\')
        );
        t.line("relative", &args, out, &format!("{{\"names\":{names}}}"));
    }
    for (root, candidate) in [
        ("/data/worktrees", "/data/worktrees/goat/lane-1"),
        ("/data/worktrees", "/data//worktrees/goat/./lane-1/"),
        ("/data/worktrees", "/data/worktrees/goat"),
        ("/data/worktrees", "/data/worktrees/goat/a/b"),
        ("/data/worktrees", "/data/worktrees-old/goat/a"),
        ("/data/worktrees", "/data/worktrees/goat/../../x"),
        ("/", "/a/b"),
        ("data", "/data/a/b"),
    ] {
        let parts = |p: &str| list(p.split('/').filter(|s| !matches!(*s, "" | ".")), quoted);
        let (out, names) = match managed_location(root.as_bytes(), candidate.as_bytes()) {
            Ok(_) => ("managed", 2),
            Err(why) => (path_code(why), 0),
        };
        let args = format!(
            "{{\"root\":{},\"candidate\":{},\"absolute\":{},\"rootNames\":{},\"candidateNames\":{}}}",
            quoted(root),
            quoted(candidate),
            root.starts_with('/') && candidate.starts_with('/'),
            parts(root),
            parts(candidate)
        );
        t.line("managed", &args, out, &format!("{{\"names\":{names}}}"));
    }
    t.text
}

struct Codec {
    trace: Trace,
    phase: &'static str,
    declared: usize,
    budget: DecodeBudget,
}

fn codec_code(why: DecodeError) -> &'static str {
    match why {
        DecodeError::Truncated => "truncated",
        DecodeError::InvalidHeader => "invalid_header",
        DecodeError::NotNegotiated => "not_negotiated",
        DecodeError::TooLarge => "too_large",
        DecodeError::BadCompression => "bad_compression",
    }
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Off => "off",
        Mode::Raw => "raw",
        Mode::Dict => "dict",
    }
}

impl Codec {
    fn line(&mut self, action: &str, args: &str, out: &str) {
        let post = format!(
            "{{\"phase\":\"{}\",\"declared\":{},\"produced\":{}}}",
            self.phase,
            self.declared,
            self.budget.produced()
        );
        self.trace.line(action, args, out, &post);
    }

    fn parse(&mut self, frame: &[u8], mode: Mode, max: usize) {
        let out = match parse_header(frame, mode, max) {
            Ok((header, _)) => {
                self.declared = header.decoded_len;
                self.budget = DecodeBudget::new(header.decoded_len);
                self.phase = if header.tag == Tag::Identity {
                    "idle"
                } else {
                    "decoding"
                };
                "ok"
            }
            Err(why) => {
                self.phase = "idle";
                self.declared = 0;
                self.budget = DecodeBudget::new(0);
                codec_code(why)
            }
        };
        let hex: String = frame
            .iter()
            .take(HEADER_LEN)
            .map(|b| format!("{b:02x}"))
            .collect();
        // Missing bytes read as zero. The length alone decides then.
        let at = |i: usize| frame.get(i).copied().unwrap_or_default();
        let declared = u32::from_be_bytes([at(4), at(5), at(6), at(7)]);
        let args = format!(
            "{{\"mode\":\"{}\",\"max\":{max},\"size\":{},\"header\":\"{hex}\",\"magic\":{},\"tag\":{},\"flags\":{},\"declared\":{declared}}}",
            mode_name(mode),
            frame.len(),
            frame.starts_with(b"Z1"),
            at(2),
            at(3),
        );
        self.line("parse", &args, out);
    }

    fn encode(&mut self, tag: Tag, len: usize) {
        let (out, hex) = match encode_header(tag, len) {
            Ok(h) => ("ok", h.iter().map(|b| format!("{b:02x}")).collect()),
            Err(why) => (codec_code(why), String::new()),
        };
        let args = format!(
            "{{\"tag\":{},\"len\":{len},\"header\":\"{hex}\"}}",
            tag.byte()
        );
        self.line("encode", &args, out);
    }

    fn chunk(&mut self, n: usize) {
        let out = match self.budget.accept(n) {
            Ok(()) => "accepted",
            Err(why) => {
                self.phase = "failed";
                codec_code(why)
            }
        };
        self.line("chunk", &format!("{{\"n\":{n}}}"), out);
    }

    fn finish(&mut self) {
        let out = match self.budget.finish() {
            Ok(()) => {
                self.phase = "idle";
                "complete"
            }
            Err(why) => {
                self.phase = "failed";
                codec_code(why)
            }
        };
        self.line("finish", "{}", out);
    }

    fn outbound(&mut self, mode: Mode, compressible: bool, raw: usize, packed: usize) {
        let out = match outbound_tag(mode, compressible, raw, packed) {
            None => "plain",
            Some(Tag::Identity) => "identity",
            Some(Tag::ZstdRaw) => "zstd_raw",
            Some(Tag::ZstdDict) => "zstd_dict",
        };
        let args = format!(
            "{{\"mode\":\"{}\",\"compressible\":{compressible},\"raw\":{raw},\"packed\":{packed}}}",
            mode_name(mode)
        );
        self.line("outbound", &args, out);
    }
}

fn codec() -> String {
    let mut c = Codec {
        trace: Trace::new("ws_z1_codec"),
        phase: "idle",
        declared: 0,
        budget: DecodeBudget::new(0),
    };
    c.line("init", &format!("{{\"cap\":{FRAME_CAP}}}"), "ok");
    c.encode(Tag::ZstdRaw, 1_000);
    c.encode(Tag::ZstdDict, FRAME_CAP + 1);
    c.parse(b"Z1\x01\x00\x00\x00\x03\xe8....", Mode::Raw, FRAME_CAP);
    c.chunk(600);
    c.chunk(400);
    c.finish();
    c.parse(b"Z1\x02\x00\x00\x00\x03\xe8....", Mode::Dict, FRAME_CAP);
    c.chunk(999);
    c.chunk(2);
    c.finish();
    c.parse(b"Z1\x01\x00\x00\x00\x00\x0a..", Mode::Raw, FRAME_CAP);
    c.chunk(9);
    c.finish();
    c.parse(b"Z1\x00\x00\x00\x00\x00\x02ok", Mode::Raw, FRAME_CAP);
    c.parse(b"Z1\x00\x00\x00\x00\x00\x03ok", Mode::Raw, FRAME_CAP);
    c.parse(b"Z1\x02\x00\x00\x00\x00\x02ok", Mode::Raw, FRAME_CAP);
    c.parse(b"Z1\x01\x00\x00\x00\x00\x02ok", Mode::Off, FRAME_CAP);
    c.parse(b"Z1\x01\x01\x00\x00\x00\x02ok", Mode::Raw, FRAME_CAP);
    c.parse(b"Z1\x07\x00\x00\x00\x00\x02ok", Mode::Raw, FRAME_CAP);
    c.parse(b"{\"type\":", Mode::Dict, FRAME_CAP);
    c.parse(b"Z1\x01", Mode::Raw, FRAME_CAP);
    c.parse(b"Z1\x01\x00\x00\x00\x00\x65ok", Mode::Raw, 100);
    c.parse(b"Z1\x01\x00\x00\x80\x00\x01ok", Mode::Raw, FRAME_CAP + 9);
    c.outbound(Mode::Raw, true, 512, 503);
    c.outbound(Mode::Raw, true, 512, 504);
    c.outbound(Mode::Dict, true, 64, 20);
    c.outbound(Mode::Dict, false, 9_000, 20);
    c.outbound(Mode::Off, true, 9_000, 20);
    c.trace.text
}

struct Ring {
    trace: Trace,
    ring: ReplayRing<u64, 3>,
    costs: Vec<u64>,
}

impl Ring {
    fn line(&mut self, action: &str, args: &str, out: &str, sent: &[u64]) {
        // Costs are what this file pushed and the kernel kept. The byte total and length are the kernel's own.
        let kept = self.costs.split_off(self.costs.len() - self.ring.len());
        self.costs = kept;
        let post = format!(
            "{{\"epoch\":{},\"last\":{},\"bytes\":{},\"costs\":{},\"sent\":{}}}",
            self.ring.epoch(),
            self.ring.last_seq(),
            self.ring.bytes(),
            list(&self.costs, u64::to_string),
            list(sent, u64::to_string),
        );
        self.trace.line(action, args, out, &post);
    }

    fn push(&mut self, seq: u64, cost: u64) {
        let out = match self.ring.push(seq, seq, cost) {
            Ok(pushed) => {
                self.costs.push(cost);
                if pushed.kept { "kept" } else { "dropped" }
            }
            Err(PushRefusal::NotConsecutive { .. }) => "not_consecutive",
            Err(PushRefusal::SequenceExhausted) => "sequence_exhausted",
        };
        self.line(
            "push",
            &format!("{{\"seq\":{seq},\"cost\":{cost}}}"),
            out,
            &[],
        );
    }

    fn resume(&mut self, epoch: u64, after: u64) {
        let (out, sent) = match self.ring.resume(epoch, after) {
            Ok(events) => ("resumed", events.map(|(_, item)| *item).collect()),
            Err(ResetReason::EpochChanged) => ("epoch_changed", vec![]),
            Err(ResetReason::InvalidCursor) => ("invalid_cursor", vec![]),
            Err(ResetReason::TooFarBehind) => ("too_far_behind", vec![]),
        };
        self.line(
            "resume",
            &format!("{{\"epoch\":{epoch},\"after\":{after}}}"),
            out,
            &sent,
        );
    }

    fn begin_epoch(&mut self, epoch: u64, last: u64) {
        let out = match self.ring.begin_epoch(epoch, last) {
            Ok(()) => "ok",
            Err(_) => "epoch_reused",
        };
        self.line(
            "begin_epoch",
            &format!("{{\"epoch\":{epoch},\"last\":{last}}}"),
            out,
            &[],
        );
    }
}

fn ring() -> String {
    let (epoch, last, max_bytes) = (1, 0, 100);
    let mut r = Ring {
        trace: Trace::new("replay_ring"),
        ring: ReplayRing::new(epoch, last, max_bytes),
        costs: vec![],
    };
    let args =
        format!("{{\"frames\":3,\"maxBytes\":{max_bytes},\"epoch\":{epoch},\"last\":{last}}}");
    r.line("init", &args, "ok", &[]);
    r.resume(1, 0);
    for seq in 1..=5 {
        r.push(seq, 10 + seq);
    }
    r.resume(1, 2);
    r.resume(1, 1);
    r.resume(1, 4);
    r.resume(1, 5);
    r.resume(1, 6);
    r.push(7, 10);
    r.push(6, 80);
    r.resume(1, 4);
    r.push(7, 101);
    r.resume(1, 6);
    r.push(8, 100);
    r.resume(1, 7);
    r.begin_epoch(1, 0);
    r.begin_epoch(2, 3);
    r.resume(1, 8);
    r.resume(2, 2);
    r.push(4, 1);
    r.resume(2, 3);
    r.trace.text
}
