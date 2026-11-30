//! Peak memory of sealing one large tool output (lane E fix-forward of P2-B's cc-02 review): the
//! output is moved and redacted in place, never cloned first, and a dynamic tool's JSON text is
//! never built whole. A counting allocator per thread measures the peak above what was live before.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use goat2_thread_store::contract::TurnItemBody;
use serde_json::{Value, json};

struct Counting;

thread_local! {
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

fn count(delta: isize) {
    let _ = LIVE.try_with(|live| {
        let now = live.get() + delta;
        live.set(now);
        let _ = PEAK.try_with(|peak| {
            if now > peak.get() {
                peak.set(now)
            }
        });
    });
}

// SAFETY: every call is forwarded to the system allocator unchanged; only sizes are counted.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            count(layout.size() as isize);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        count(-(layout.size() as isize));
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            count(new_size as isize - layout.size() as isize);
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Bytes allocated at the peak of `f`, above what was live when it started.
fn peak_during(f: impl FnOnce()) -> isize {
    let base = LIVE.with(Cell::get);
    PEAK.with(|peak| peak.set(base));
    f();
    PEAK.with(Cell::get) - base
}

const SIZE: usize = 16 * 1024 * 1024;

fn big_text() -> String {
    "build step ok, Bearer abcdefgh12345678 sent\n".repeat(SIZE / 43)
}

fn dynamic(output: Value) -> TurnItemBody {
    TurnItemBody::DynamicTool {
        tool_name: Some("t".into()),
        input: Value::Null,
        output: Some(output),
        output_omitted: None,
        tool_summary: None,
        output_meta: None,
    }
}

/// The shared ruleset itself holds two working copies of the text it reads (goat2-secret-redaction
/// redact_with); sealing adds nothing of the output's size on top: no clone of the original and no
/// whole JSON text. Before this, a dynamic output was cloned and its JSON text built whole (3x and
/// more).
#[test]
fn sealing_a_large_output_makes_no_extra_copy() {
    let limit = (SIZE as f64 * 2.5) as isize;
    for (name, mut body) in [
        ("dynamic string", dynamic(Value::String(big_text()))),
        (
            "dynamic object",
            dynamic(json!({"stdout": big_text(), "exit": 0})),
        ),
        (
            "command",
            TurnItemBody::CommandExecution {
                input: "make".into(),
                command_actions: None,
                output: Some(big_text()),
                output_omitted: None,
                output_indicates_failure: None,
                exit_code: None,
            },
        ),
    ] {
        let peak = peak_during(|| goat2_thread_store::seal_tool_output(&mut body));
        eprintln!("{name}: peak {:.2}x the output", peak as f64 / SIZE as f64);
        assert!(
            peak < limit,
            "{name}: peak {peak} bytes for a {SIZE}-byte output"
        );
        let kept = match &body {
            TurnItemBody::DynamicTool {
                output: Some(v), ..
            } => v.to_string(),
            TurnItemBody::CommandExecution {
                output: Some(o), ..
            } => o.clone(),
            other => panic!("{name}: {other:?}"),
        };
        assert!(
            kept.len() <= goat2_contracts::limits::TOOL_OUTPUT_BLOB_MAX_BYTES,
            "{name}"
        );
        assert!(!kept.contains("abcdefgh12345678"), "{name}");
    }
}
