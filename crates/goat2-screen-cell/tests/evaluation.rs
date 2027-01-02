// discipline-allow: test-bloat-ratio executes src/extract_page.js table grid and bulletin extraction inside ScreenCell
use std::time::{Duration, Instant};

use goat2_screen_cell::{CONSOLE_BYTES, RETURN_BYTES, SOURCE_BYTES, ScreenCell, Status};
use serde_json::json;

fn run(cell: &mut ScreenCell, source: &str) -> goat2_screen_cell::Evaluation {
    cell.evaluate(source, Duration::from_secs(3))
}

#[test]
fn state_is_plain_persistent_and_reset_replaces_the_context() {
    let mut cell = ScreenCell::new().unwrap();
    assert_eq!(
        run(
            &mut cell,
            "Object.getPrototypeOf(screen.state) === Object.prototype"
        )
        .value,
        Some(json!(true))
    );
    assert_eq!(
        run(&mut cell, "screen.state.count = 41").status,
        Status::Completed
    );
    assert_eq!(
        run(&mut cell, "screen.state.count += 1").value,
        Some(json!(42))
    );
    cell.reset().unwrap();
    assert_eq!(run(&mut cell, "screen.state.count").value, None);
}

#[test]
fn undefined_and_null_have_distinct_results() {
    let mut cell = ScreenCell::new().unwrap();
    let undefined = run(&mut cell, "undefined");
    assert_eq!(
        (undefined.status, undefined.value),
        (Status::Completed, None)
    );
    let null = run(&mut cell, "null");
    assert_eq!(
        (null.status, null.value),
        (Status::Completed, Some(json!(null)))
    );
    assert_eq!(
        run(&mut cell, "({x: null, y: undefined})").value,
        Some(json!({"x": null}))
    );
}

#[test]
fn source_cap_counts_utf8_bytes_and_rejects_before_execution() {
    let mut cell = ScreenCell::new().unwrap();
    let source = format!("/*{}*/", "é".repeat((SOURCE_BYTES - 4) / 2));
    assert_eq!(source.len(), SOURCE_BYTES);
    assert_eq!(run(&mut cell, &source).status, Status::Completed);
    let too_long = format!("screen.state.bad = 1;/*{}*/", "é".repeat(SOURCE_BYTES / 2));
    assert_eq!(run(&mut cell, &too_long).status, Status::Failed);
    assert_eq!(run(&mut cell, "screen.state.bad").value, None);
}

#[test]
fn interruption_covers_execution_jobs_and_serialization() {
    let mut cell = ScreenCell::new().unwrap();
    let start = Instant::now();
    let result = cell.evaluate("while (true) {}", Duration::from_millis(30));
    assert_eq!(result.status, Status::Deadline);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(run(&mut cell, "2 + 2").value, Some(json!(4)));
    let result = cell.evaluate(
        "({toJSON() { while (true) {} }})",
        Duration::from_millis(30),
    );
    assert_eq!(result.status, Status::Deadline);
    let result = cell.evaluate(
        "Promise.resolve().then(() => { while (true) {} })",
        Duration::from_millis(30),
    );
    assert_eq!(result.status, Status::Deadline);
    cell.reset().unwrap();
    let result = cell.evaluate(
        "function again() { Promise.resolve().then(again) }; again(); 1",
        Duration::from_millis(30),
    );
    assert_eq!(result.status, Status::Deadline);
    cell.reset().unwrap();
    let result = cell.evaluate(
        "Promise.resolve().then(() => { while (true) {} }); \
         Promise.resolve().then(() => screen.state.leaked = true); 1",
        Duration::from_millis(30),
    );
    assert_eq!(result.status, Status::Deadline);
    assert!(run(&mut cell, "1").error.unwrap().message.contains("Reset"));
    cell.reset().unwrap();
    assert_eq!(run(&mut cell, "screen.state.leaked").value, None);
    assert_eq!(run(&mut cell, "1").value, Some(json!(1)));
    assert_eq!(
        cell.evaluate("screen.state.x = 1", Duration::ZERO).status,
        Status::Deadline
    );
    assert_eq!(run(&mut cell, "screen.state.x").value, None);
}

#[test]
fn memory_and_stack_exhaustion_are_reported_and_recoverable() {
    let mut cell = ScreenCell::new().unwrap();
    let memory = run(&mut cell, "new ArrayBuffer(20 * 1024 * 1024)");
    assert_eq!(memory.status, Status::ResourceExhausted, "{memory:?}");
    let stack = run(&mut cell, "(function recurse() { return recurse() })()");
    assert_eq!(stack.status, Status::ResourceExhausted, "{stack:?}");
    assert_eq!(run(&mut cell, "7").value, Some(json!(7)));
}

#[test]
fn guest_exceptions_are_bounded_and_hostile_accessors_do_not_panic() {
    let mut cell = ScreenCell::new().unwrap();
    let error = run(
        &mut cell,
        "throw Object.assign(new Error('é'.repeat(2000)), {name: 'n'.repeat(200)})",
    );
    assert_eq!(error.status, Status::Failed);
    let error = error.error.unwrap();
    assert!(error.name.len() <= 80);
    assert!(error.message.len() <= 1024);
    assert!(error.message.starts_with('é'));
    let error = run(
        &mut cell,
        "throw { get name() { throw 1 }, get message() { throw 2 } }",
    );
    assert_eq!(error.status, Status::Failed);
    assert_eq!(error.error.unwrap().name, "Error");
    let error = run(&mut cell, "throw 'bad'");
    assert_eq!(error.error.unwrap().message, "bad");
    let error = cell.evaluate(
        "throw { get name() { while (true) {} } }",
        Duration::from_millis(30),
    );
    assert_eq!(error.status, Status::Deadline);
    assert_eq!(run(&mut cell, "1").value, Some(json!(1)));
}

#[test]
fn console_is_bounded_per_cell_by_lines_and_utf8_bytes() {
    let mut cell = ScreenCell::new().unwrap();
    let result = run(&mut cell, "for (let i=0; i<65; i++) console.log(i); 'done'");
    assert_eq!(result.status, Status::OutputLimit);
    assert_eq!(result.console.len(), 64);
    assert_eq!(result.value, Some(json!("done")));
    assert!(result.console_truncated);
    let result = run(&mut cell, "console.log('é'.repeat(8192)); console.log('x')");
    assert_eq!(result.status, Status::OutputLimit);
    assert_eq!(result.console.len(), 1);
    assert_eq!(result.console[0].len(), CONSOLE_BYTES);
    assert!(result.console_truncated);
    let result = run(&mut cell, "console.log('ok', 2)");
    assert_eq!(result.status, Status::Completed);
    assert_eq!(result.console, ["ok 2"]);
    assert!(!result.console_truncated);
    let result = run(
        &mut cell,
        "console.log('before'); throw new Error('failure')",
    );
    assert_eq!(result.status, Status::Failed);
    assert_eq!(result.console, ["before"]);
}

#[test]
fn json_return_limit_is_in_bytes_and_serialization_errors_are_failures() {
    let mut cell = ScreenCell::new().unwrap();
    // JSON quotes consume two bytes.
    let result = run(&mut cell, "'x'.repeat(65534)");
    assert_eq!(result.status, Status::Completed);
    assert_eq!(
        serde_json::to_vec(&result.value.unwrap()).unwrap().len(),
        RETURN_BYTES
    );
    let result = run(&mut cell, "'é'.repeat(32768)");
    assert_eq!(result.status, Status::OutputLimit);
    assert!(result.value_truncated);
    assert_eq!(result.value, None);
    let result = run(&mut cell, "const x = {}; x.x = x; x");
    assert_eq!(result.status, Status::Failed);
    assert_eq!(result.error.unwrap().name, "TypeError");
}

#[test]
fn promises_settle_jobs_and_rejections_are_not_successes() {
    let mut cell = ScreenCell::new().unwrap();
    assert_eq!(
        run(&mut cell, "await Promise.resolve(12)").value,
        Some(json!(12))
    );
    assert_eq!(
        run(&mut cell, "Promise.resolve().then(() => 23)").value,
        Some(json!(23))
    );
    let result = run(
        &mut cell,
        "Promise.resolve().then(() => { screen.state.job = 9 }); 1",
    );
    assert_eq!(result.status, Status::Completed);
    assert_eq!(run(&mut cell, "screen.state.job").value, Some(json!(9)));
    let result = run(
        &mut cell,
        "({toJSON() { Promise.resolve().then(() => screen.state.serialized = 11); return 3 }})",
    );
    assert_eq!(result.value, Some(json!(3)));
    assert_eq!(
        run(&mut cell, "screen.state.serialized").value,
        Some(json!(11))
    );
    let result = run(&mut cell, "Promise.reject(new TypeError('no'))");
    assert_eq!(result.status, Status::Failed);
    assert_eq!(result.error.unwrap().name, "TypeError");
    let result = run(&mut cell, "await new Promise(() => {})");
    assert_eq!(result.status, Status::Failed);
    assert!(result.error.unwrap().message.contains("did not settle"));
    assert_eq!(run(&mut cell, "1").status, Status::Failed);
    cell.reset().unwrap();
    assert_eq!(run(&mut cell, "1").value, Some(json!(1)));
}

#[test]
fn suspended_guest_promise_requires_reset_even_if_the_cell_returned() {
    let mut cell = ScreenCell::new().unwrap();
    let result = run(
        &mut cell,
        "globalThis.release = null; new Promise(r => release = r).then(() => screen.state.leaked = true); 1",
    );
    assert_eq!(result.status, Status::Failed);
    assert!(result.error.unwrap().message.contains("suspended"));
    assert_eq!(run(&mut cell, "release()").status, Status::Failed);
    cell.reset().unwrap();
    assert_eq!(run(&mut cell, "screen.state.leaked").value, None);
    let result = run(
        &mut cell,
        "globalThis.release = null; new Promise(r => release = r).then(() => screen.state.leaked = true); throw Error('stop')",
    );
    assert_eq!(result.status, Status::Failed);
    assert_eq!(run(&mut cell, "release()").status, Status::Failed);
}

#[test]
fn extract_page_preserves_colspan_rowspan_and_bulletin_structures() {
    let raw = include_str!("../src/extract_page.js");
    let stripped: String = raw[raw.find("(function").unwrap()..]
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .map(|line| line.trim_start_matches(' '))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        stripped.len() <= 15_800,
        "extract_page.js stripped size {} leaves insufficient headroom under 16384",
        stripped.len()
    );

    let mut cell = ScreenCell::new().unwrap();
    let script = format!(
        r##"(() => {{
        const extract = {extract};
        class El {{
          constructor(tag, attrs = {{}}, text = '') {{
            this.tagName = tag.toUpperCase();
            this.attrs = attrs;
            this.children = [];
            this.parentElement = null;
            this._text = text;
          }}
          append(...kids) {{
            for (const k of kids) {{ k.parentElement = this; this.children.push(k); }}
            return this;
          }}
          get innerText() {{
            return this.children.length ? this.children.map((c) => c.innerText).join(' ') : this._text;
          }}
          get colSpan() {{ return Number(this.attrs.colspan || 1); }}
          get rowSpan() {{ return Number(this.attrs.rowspan ?? 1); }}
          get rows() {{ return this.children.filter((c) => c.tagName === 'TR'); }}
          get cells() {{ return this.children.filter((c) => c.tagName === 'TD' || c.tagName === 'TH'); }}
          get tHead() {{ return this.children.find((c) => c.tagName === 'THEAD') || null; }}
          get tBodies() {{ return this.children.filter((c) => c.tagName === 'TBODY'); }}
          get tFoot() {{ return this.children.find((c) => c.tagName === 'TFOOT') || null; }}
          getAttribute(k) {{ return Object.prototype.hasOwnProperty.call(this.attrs, k) ? String(this.attrs[k]) : null; }}
          getClientRects() {{ return [{{ width: 10, height: 10 }}]; }}
          contains(other) {{
            for (let cur = other; cur; cur = cur.parentElement) if (cur === this) return true;
            return false;
          }}
          matches(sel) {{
            return sel.split(',').some((p) => {{
              const s = p.trim();
              if (s.startsWith('.')) return (this.attrs.class || '').split(/\s+/).includes(s.slice(1));
              if (s.includes('contenteditable')) return this.attrs.contenteditable === 'true';
              if (s === 'textarea') return this.tagName === 'TEXTAREA';
              if (s === 'a[href]') return this.tagName === 'A' && Boolean(this.attrs.href);
              return this.tagName === s.toUpperCase();
            }});
          }}
          closest(sel) {{
            for (let cur = this; cur; cur = cur.parentElement) if (cur.matches(sel)) return cur;
            return null;
          }}
          querySelectorAll(sel) {{
            const out = [];
            const walk = (n) => {{ for (const c of n.children) {{ if (c.matches(sel)) out.push(c); walk(c); }} }};
            walk(this);
            return out;
          }}
          querySelector(sel) {{ return this.querySelectorAll(sel)[0] || null; }}
        }}
        const h = (tag, attrs, text, ...kids) => new El(tag, attrs, text).append(...kids);
        const dataTable = h('table', {{}}, '',
          h('tbody', {{}}, '',
            h('tr', {{}}, '', h('td', {{ rowspan: 2 }}, 'Engineering'), h('td', {{}}, '', h('a', {{ href: 'https://example.test/alice' }}, 'Alice')), h('td', {{}}, '95')),
            h('tr', {{}}, '', h('td', {{}}, 'Bob'), h('td', {{}}, '88')),
            h('tr', {{}}, '', h('td', {{ colspan: 2 }}, 'Total'), h('td', {{}}, '183')),
          ),
        );
        const bulletinTable = h('table', {{}}, '',
          h('tbody', {{}}, '',
            h('tr', {{}}, '', h('th', {{}}, 'Title'), h('td', {{ colspan: 3 }}, 'Q4 Release')),
            h('tr', {{}}, '', h('th', {{}}, 'Author'), h('td', {{}}, 'Alice'), h('th', {{}}, 'Date'), h('td', {{}}, '2027-01-02')),
            h('tr', {{}}, '', h('th', {{}}, 'Draft'), h('td', {{ contenteditable: 'true' }}, 'typed secret')),
            h('tr', {{}}, '', h('th', {{}}, 'Bearer'), h('td', {{}}, 'tok1234567890abcdef')),
            h('tr', {{}}, '', h('th', {{}}, '4111   1111'), h('td', {{}}, '1111   1111')),
            h('tr', {{}}, '', h('th', {{ rowspan: 0 }}, 'Attachments'), h('td', {{}}, 'spec.pdf')),
            h('tr', {{}}, '', h('td', {{}}, 'slides.pdf')),
          ),
        );
        const carriedSecretTable = h('table', {{}}, '',
          h('tbody', {{}}, '',
            h('tr', {{}}, '', h('td', {{}}, 'Bearer'), h('td', {{ rowspan: 2 }}, 'tok1234567890abcdef')),
            h('tr', {{}}, '', h('td', {{}}, 'Next')),
          ),
        );
        const carriedHdrTable = h('table', {{}}, '',
          h('tbody', {{}}, '',
            h('tr', {{}}, '', h('th', {{ rowspan: 2 }}, 'Group'), h('td', {{}}, 'Alpha')),
            h('tr', {{}}, '', h('td', {{}}, 'Cookie: sid=tok1234567890abcdef')),
          ),
        );
        const bulletinDl = h('dl', {{}}, '',
          h('dt', {{}}, 'Owner'), h('dd', {{}}, 'Core Team'),
          h('dt', {{}}, 'Tags'), h('dd', {{}}, 'browser'), h('dd', {{}}, 'tables'),
          h('dt', {{}}, 'Auth'), h('dd', {{}}, 'Bearer'), h('dd', {{}}, 'tok1234567890abcdef'),
        );
        const root = h('body', {{}}, '', dataTable, bulletinTable, carriedSecretTable, carriedHdrTable, bulletinDl);
        globalThis.TextEncoder = class {{ encode(s) {{ return {{ length: s.length }}; }} }};
        globalThis.document = {{
          createRange: () => ({{ selectNodeContents() {{}}, getClientRects: () => [{{ width: 10, height: 10 }}] }}),
          querySelector: (s) => {{
            if (s === 'table.data tr') return dataTable.tBodies[0].rows[0];
            if (s === 'table.bulletin tr') return bulletinTable.tBodies[0].rows[0];
            if (s === 'table.secret tr') return carriedSecretTable.tBodies[0].rows[0];
            if (s === 'table.hdr tr') return carriedHdrTable.tBodies[0].rows[0];
            if (s === 'dl') return bulletinDl;
            return root.querySelector(s);
          }},
          querySelectorAll: (s) => {{
            if (s === 'table.data tr') return dataTable.tBodies[0].rows;
            if (s === 'table.bulletin tr') return bulletinTable.tBodies[0].rows;
            if (s === 'table.secret tr') return carriedSecretTable.tBodies[0].rows;
            if (s === 'table.hdr tr') return carriedHdrTable.tBodies[0].rows;
            if (s === 'dl') return [bulletinDl];
            return root.querySelectorAll(s);
          }},
        }};
        const cols = extract({{
          rows: 'table.data tr', maxRows: 10, maxChars: 10000,
          fields: [
            {{ selector: 'td:nth-child(1)', get: 'text' }},
            {{ selector: 'td + td', get: 'text' }},
            {{ selector: 'td:nth-child(3)', get: 'text' }},
            {{ selector: 'td a', get: 'text' }},
          ],
        }});
        const dataWhole = extract({{
          rows: 'table.data tr', maxRows: 10, maxChars: 10000,
          fields: [{{ get: 'text' }}],
        }});
        const bulletin = extract({{
          rows: 'table.bulletin tr', maxRows: 10, maxChars: 10000,
          fields: [{{ get: 'text' }}],
        }});
        const carriedPos = extract({{
          rows: 'table.secret tr', maxRows: 10, maxChars: 10000,
          fields: [{{ selector: 'td + td', get: 'text' }}],
        }});
        const carriedWhole = extract({{
          rows: 'table.secret tr', maxRows: 10, maxChars: 10000,
          fields: [{{ get: 'text' }}],
        }});
        const carriedHdr = extract({{
          rows: 'table.hdr tr', maxRows: 10, maxChars: 10000,
          fields: [{{ get: 'text' }}],
        }});
        const dl = extract({{
          rows: 'dl', maxRows: 10, maxChars: 10000,
          fields: [{{ get: 'text' }}],
        }});
        return {{
          cols: cols[3].map((r) => r[1]),
          row2WitnessHasCarried: cols[3][1][0].some((p) => p.includes('Engineering')) && cols[3][1][2].split(' ')[0] !== 'a',
          carriedOriginWitness: carriedPos[3][1][0].some((p) => p.includes('Bearer') && p.includes('tok1234567890abcdef')),
          carriedRow2Whole: carriedWhole[3][1][1][0],
          carriedHdrRow2: carriedHdr[3][1][1][0],
          dataWhole: dataWhole[3].map((r) => r[1][0]),
          bulletin: bulletin[3].map((r) => r[1][0]),
          dl: dl[3].map((r) => r[1][0]),
        }};
        }})()"##,
        extract = raw
    );
    // Keep stripped extract_page.js small enough for a 12-column collect() continuation under 16384 chars.
    let stripped_len: usize = raw[raw.find("(function").expect("iife")..]
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .map(|line| line.trim_start().len() + 1)
        .sum();
    assert!(
        stripped_len <= 15_000,
        "stripped extract_page.js grew too large: {stripped_len}"
    );
    let eval = run(&mut cell, &script);
    assert_eq!(eval.status, Status::Completed, "{eval:?}");
    assert_eq!(
        eval.value,
        Some(json!({
            "cols": [
                ["Engineering", "Alice", "95", "Alice"],
                ["Engineering", "Bob", "88", null],
                ["Total", "Total", "183", null],
            ],
            "row2WitnessHasCarried": true,
            "carriedOriginWitness": true,
            "carriedRow2Whole": false,
            "carriedHdrRow2": false,
            "dataWhole": [
                "Engineering\tAlice\t95",
                "Engineering\tBob\t88",
                "Total\t183",
            ],
            "bulletin": [
                "Title: Q4 Release",
                "Author: Alice\nDate: 2027-01-02",
                false,
                "Bearer tok1234567890abcdef",
                "4111   1111 1111   1111",
                "Attachments: spec.pdf",
                "Attachments: slides.pdf",
            ],
            "dl": [
                "Owner: Core Team\nTags: browser, tables\nAuth: Bearer tok1234567890abcdef",
            ],
        }))
    );
}
