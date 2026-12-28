//! The format readers and their limits, and the document queue without a worker process (the worker
//! itself is tested in tests/document_worker.rs).

use std::sync::Arc;

use goat2_contracts::{
    BlobRef, ChatAttachment, ChatAttachmentTypeKnown, InputId, LogEvent, ThreadId,
};

use super::ooxml::{MAX_CELLS, MAX_ENTRIES, MAX_SLIDES};
use super::queue::{Documents, enqueue};
use super::source::DocumentRef;
use super::*;
use crate::search::tests::{created, input, run_finished, run_started};
use crate::search::{SearchIndex, SearchRequest, SearchingStore, lock};
use crate::store::{LaneAStore, ThreadStore};

#[path = "testdata/build.rs"]
mod build;

fn text(bytes: &[u8], format: DocumentFormat) -> String {
    extract(bytes, format).unwrap().text
}

#[test]
fn every_format_gives_its_text() {
    let docx = build::package(&[
        (
            "word/document.xml",
            "<w:document><w:p><w:r><w:t>First</w:t><w:tab/><w:t xml:space=\"preserve\"> &amp; second</w:t></w:r></w:p>\
             <mc:AlternateContent><mc:Choice><w:p><w:t>Shape</w:t></w:p></mc:Choice>\
             <mc:Fallback><w:p><w:t>Shape</w:t></w:p></mc:Fallback></mc:AlternateContent>\
             <w:p><w:instrText>HIDDEN</w:instrText><w:t>한국어 문장</w:t></w:p></w:document>",
        ),
        (
            "word/footnotes.xml",
            "<w:footnotes><w:p><w:t>A note</w:t></w:p></w:footnotes>",
        ),
        (
            "word/header2.xml",
            "<w:hdr><w:p><w:t>Head</w:t></w:p></w:hdr>",
        ),
    ]);
    assert_eq!(
        text(&docx, DocumentFormat::Docx),
        "First\t & second\nShape\n한국어 문장\n\nHead\n\nA note"
    );
    assert_eq!(
        text(&build::xlsx("Rent"), DocumentFormat::Xlsx),
        "Budget\nRent\t42\tinline"
    );
    let many: Vec<String> = (1..=11).map(|n| format!("slide {n}")).collect();
    let many: Vec<&str> = many.iter().map(|s| &**s).collect();
    let slides = text(&build::pptx(&many), DocumentFormat::Pptx);
    assert!(slides.starts_with("slide 1\n\nslide 2\n"), "{slides}");
    assert!(slides.ends_with("slide 10\n\nslide 11"), "{slides}");
    let pdf = text(
        include_bytes!("testdata/printed-report.pdf"),
        DocumentFormat::Pdf,
    );
    assert!(
        pdf.contains("Revenue grew 12%") && pdf.contains("분기 매출이"),
        "{pdf}"
    );
    let pdf = text(
        include_bytes!("testdata/structured.pdf"),
        DocumentFormat::Pdf,
    );
    assert!(pdf.contains("Invoice #2041"), "{pdf}");
}

#[test]
fn files_without_text_and_locked_files_say_so() {
    let scanned = extract(include_bytes!("testdata/scanned.pdf"), DocumentFormat::Pdf).unwrap();
    assert_eq!(scanned.text, "");
    assert_eq!(
        extract(
            include_bytes!("testdata/encrypted.pdf"),
            DocumentFormat::Pdf
        ),
        Err(ReadError::Encrypted)
    );
    let compound = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1, 0, 0];
    assert_eq!(
        extract(&compound, DocumentFormat::Docx),
        Err(ReadError::Encrypted)
    );
    for format in DocumentFormat::ALL {
        assert!(matches!(
            extract(b"not a file", format),
            Err(ReadError::Malformed(_))
        ));
    }
    // Cut in the middle.
    let whole = build::docx("text");
    assert!(extract(&whole[..whole.len() / 2], DocumentFormat::Docx).is_err());
}

#[test]
fn a_part_that_unpacks_too_far_is_refused() {
    let bomb = build::docx(&" ".repeat(40 * 1024 * 1024));
    assert!(bomb.len() < 200 * 1024, "{}", bomb.len());
    assert!(matches!(
        extract(&bomb, DocumentFormat::Docx),
        Err(ReadError::Limit(_))
    ));
    // Many small tags, so no single run is too long: the ratio stops it.
    let tags = "<w:p/>".repeat(3 * 1024 * 1024);
    let bomb = build::package(&[("word/document.xml", &tags)]);
    assert_eq!(
        extract(&bomb, DocumentFormat::Docx),
        Err(ReadError::Limit(
            "a part unpacks to too many times its size"
        ))
    );
}

#[test]
fn a_document_type_is_refused() {
    let entities = build::package(&[(
        "word/document.xml",
        "<!DOCTYPE d [<!ENTITY a 'aaaa'><!ENTITY b '&a;&a;&a;'>]><w:p><w:t>&b;</w:t></w:p>",
    )]);
    assert!(matches!(
        extract(&entities, DocumentFormat::Docx),
        Err(ReadError::Malformed(_))
    ));
}

#[test]
fn too_many_entries_are_refused_before_the_zip_is_read() {
    let mut bytes = Vec::new();
    for _ in 0..=MAX_ENTRIES {
        bytes.extend_from_slice(b"PK\x01\x02");
    }
    assert_eq!(
        extract(&bytes, DocumentFormat::Xlsx),
        Err(ReadError::Limit("too many zip entries"))
    );
}

#[test]
fn text_cells_and_slides_are_cut_at_their_limits() {
    let words: String = (0..60_000).map(|n| format!("w{n} ")).collect();
    let long = extract(&build::docx(&words), DocumentFormat::Docx).unwrap();
    assert!(long.truncated && long.text.len() <= MAX_TEXT_BYTES);
    assert!(long.text.starts_with("w0 w1 "));

    let cells: String = (0..=MAX_CELLS)
        .map(|n| format!("<c><v>{n}</v></c>"))
        .collect();
    let sheet = build::package(&[(
        "xl/worksheets/sheet1.xml",
        &format!("<worksheet><row>{cells}</row><row><c><v>last</v></c></row></worksheet>"),
    )]);
    // Filled cells reach the text limit first, empty ones the cell limit.
    let read = extract(&sheet, DocumentFormat::Xlsx).unwrap();
    assert!(read.truncated && !read.text.contains("last"));
    let empty: String = (0..=MAX_CELLS)
        .map(|n| format!("<c r=\"A{n}\"><f>x</f></c>"))
        .collect();
    let sheet = build::package(&[(
        "xl/worksheets/sheet1.xml",
        &format!("<worksheet><row>{empty}<c><v>last</v></c></row></worksheet>"),
    )]);
    let read = extract(&sheet, DocumentFormat::Xlsx).unwrap();
    assert!(read.truncated && read.text.is_empty(), "{:?}", read.text);

    let slides: Vec<&str> = (0..=MAX_SLIDES).map(|_| "s").collect();
    assert!(
        extract(&build::pptx(&slides), DocumentFormat::Pptx)
            .unwrap()
            .truncated
    );
}

// ---- The queue ----

struct Fixture {
    _dir: tempfile::TempDir,
    index: Arc<SearchIndex>,
    store: SearchingStore,
}

fn open() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    let store = SearchingStore::new(Arc::new(lane), index.clone());
    index.catch_up(&store).unwrap();
    Fixture {
        _dir: dir,
        index,
        store,
    }
}

fn attachment(store: &dyn ThreadStore, id: &ThreadId, name: &str, bytes: &[u8]) -> ChatAttachment {
    let blob: BlobRef = store.put_blob(id, name, bytes).unwrap();
    ChatAttachment {
        kind: ChatAttachmentTypeKnown::File.into(),
        id: "att".into(),
        name: name.into(),
        mime_type: "application/octet-stream".into(),
        size_bytes: bytes.len() as u64,
        blob: Some(blob),
        duration_ms: None,
        width: None,
        height: None,
    }
}

fn accepted(id: &str, text: &str, attachments: Vec<ChatAttachment>) -> LogEvent {
    let LogEvent::InputAccepted(mut event) = input(id, text) else {
        unreachable!("input() makes an accepted input");
    };
    event.attachments = attachments;
    LogEvent::InputAccepted(event)
}

fn delivered_input(id: &str) -> LogEvent {
    run_started(&format!("run-{id}"), &[id])
}

fn base_created(title: &str) -> goat2_contracts::ThreadCreated {
    created(title, None)
}

fn hits(index: &SearchIndex, query: &str) -> Vec<crate::search::SearchMatch> {
    index
        .search(&SearchRequest {
            query: query.into(),
            limit: 50,
            context: 1,
            ..SearchRequest::default()
        })
        .unwrap()
        .matches
}

fn read_with(index: &SearchIndex, text: &str) {
    index.finish_next_document(text);
}

#[test]
fn a_damaged_document_index_is_filled_again_without_reading_the_document() {
    let f = open();
    let id = ThreadId::from("docs");
    f.store.create(&id, base_created("Quiet title")).unwrap();
    let file = attachment(&f.store, &id, "plan.docx", b"bytes");
    f.store
        .append(
            &id,
            vec![
                accepted("in-1", "please look", vec![file]),
                delivered_input("in-1"),
            ],
        )
        .unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    let long = format!("{} zanzibar 바나나", "filler words ".repeat(3000));
    read_with(&f.index, &long);
    let pieces = f.index.document_pieces();
    crate::search::lock(&f.index.write)
        .execute_batch(
            "UPDATE document_search_data SET block = zeroblob(length(block)) WHERE id > 1000;
             UPDATE document_pairs_data SET block = zeroblob(length(block)) WHERE id > 1000;",
        )
        .unwrap();
    let healed = f.index.heal(crate::search::heal::START_CHECK).unwrap();
    assert_eq!(
        healed,
        goat2_thread_store::sqlite_space::FtsHealth::Repaired
    );
    assert_eq!(f.index.document_pieces(), pieces);
    for query in ["zanzibar", "바나나"] {
        assert_eq!(hits(&f.index, query).len(), 1, "{query}");
    }
}

#[test]
fn an_attachment_is_found_under_its_message_once_delivered() {
    let f = open();
    let id = ThreadId::from("docs");
    f.store.create(&id, base_created("Quiet title")).unwrap();
    let file = attachment(&f.store, &id, "plan.docx", b"bytes");
    f.store
        .append(&id, vec![accepted("in-1", "please look", vec![file])])
        .unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    assert_eq!(f.index.document_states("docs")[0].1, 0, "still queued");
    f.store.append(&id, vec![delivered_input("in-1")]).unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    assert_eq!(f.index.document_states("docs")[0].1, 1);

    let long = format!("{} zanzibar 바나나", "filler words ".repeat(3000));
    read_with(&f.index, &long);
    assert!(f.index.document_pieces() > 1);
    for query in ["zanzibar", "바나나"] {
        let found = hits(&f.index, query);
        assert_eq!(found.len(), 1, "{query}");
        assert_eq!(found[0].message_id.as_deref(), Some("in-1"));
        assert_eq!(found[0].run_id, None);
        assert!(
            found[0].snippet.starts_with("plan.docx: "),
            "{}",
            found[0].snippet
        );
        let context = found[0].context.clone().unwrap();
        assert!(context.before.is_empty() && context.after.is_empty());
    }
    // The message's own text wins an equal match.
    f.store
        .append(
            &id,
            vec![
                run_finished("run-in-1"),
                accepted("in-2", "zanzibar", vec![]),
                delivered_input("in-2"),
            ],
        )
        .unwrap();
    let found = hits(&f.index, "zanzibar");
    assert_eq!(found[0].message_id.as_deref(), Some("in-2"));

    f.store.delete(&id).unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    assert!(hits(&f.index, "바나나").is_empty());
    assert_eq!(f.index.document_pieces(), 0);
    assert!(f.index.document_states("docs").is_empty());
}

#[test]
fn a_message_of_only_a_file_is_found_and_a_cancelled_one_is_not() {
    let f = open();
    let id = ThreadId::from("only");
    f.store.create(&id, base_created("Quiet title")).unwrap();
    let a = attachment(&f.store, &id, "a.pdf", b"a");
    let b = attachment(&f.store, &id, "b.pdf", b"b");
    f.store
        .append(
            &id,
            vec![
                accepted("in-1", "", vec![a]),
                accepted("in-2", "", vec![b]),
                delivered_input("in-1"),
                LogEvent::InputChanged(goat2_contracts::InputChanged {
                    input_id: InputId::from("in-2"),
                    cancelled: Some(true),
                    text: None,
                    mode: None,
                    position: None,
                    starts_run: None,
                }),
            ],
        )
        .unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    assert_eq!(f.index.document_states("only").len(), 1);
    read_with(&f.index, "marzipan");
    assert_eq!(
        hits(&f.index, "marzipan")[0].message_id.as_deref(),
        Some("in-1")
    );

    // The same rows come out of a rebuild from the log.
    f.index.rebuild(f.store.inner().as_ref()).unwrap();
    assert_eq!(f.index.document_pieces(), 0);
    let states = f.index.document_states("only");
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].1, 1);
}

#[test]
fn a_text_that_comes_back_late_is_dropped() {
    let f = open();
    let id = ThreadId::from("late");
    f.store.create(&id, base_created("Quiet title")).unwrap();
    f.store
        .append(
            &id,
            vec![
                accepted("in-1", "see notes.pdf", vec![]),
                delivered_input("in-1"),
            ],
        )
        .unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    // A purge replaces the rows of the thread while its document is being read.
    f.index.finish_next_document_after("oldsecret", || {
        f.index
            .replace_thread(f.store.inner().as_ref(), &id)
            .unwrap();
    });
    assert_eq!(f.index.document_pieces(), 0);
    assert_eq!(f.index.document_states("late")[0].1, 1, "queued again");
    // A backfill of the thread does the same.
    let card = f.store.card(&id).unwrap();
    f.index.finish_next_document_after("oldsecret", || {
        f.index
            .backfill_thread(f.store.inner().as_ref(), &card)
            .unwrap();
    });
    assert_eq!(f.index.document_pieces(), 0);
    // So does a delete.
    f.index.finish_next_document_after("oldsecret", || {
        f.store.delete(&id).unwrap();
        assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    });
    assert_eq!(f.index.document_pieces(), 0);
}

#[test]
fn a_file_that_never_answers_is_given_up() {
    let f = open();
    let id = ThreadId::from("bad");
    f.store.create(&id, base_created("Quiet title")).unwrap();
    f.store
        .append(
            &id,
            vec![
                accepted("in-1", "see bad.pdf", vec![]),
                delivered_input("in-1"),
            ],
        )
        .unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    assert_eq!(f.index.take_for_test(), Some(false));
    assert_eq!(f.index.take_for_test(), Some(false));
    assert_eq!(f.index.take_for_test(), Some(true), "third time: given up");
}

#[test]
fn a_worker_that_cannot_start_puts_the_document_off_and_costs_no_attempt() {
    let f = open();
    let id = ThreadId::from("later");
    f.store.create(&id, base_created("Quiet title")).unwrap();
    let file = attachment(&f.store, &id, "a.pdf", b"a");
    f.store
        .append(
            &id,
            vec![accepted("in-1", "", vec![file]), delivered_input("in-1")],
        )
        .unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    assert_eq!(f.index.step_without_worker(&f.store), (true, 0));
    assert_eq!(f.index.document_states("later")[0].1, 1, "still to read");
}

#[test]
fn a_file_named_in_a_queued_message_has_the_time_of_the_message() {
    let f = open();
    let id = ThreadId::from("time");
    f.store.create(&id, base_created("Quiet title")).unwrap();
    f.store
        .append(&id, vec![accepted("in-1", "see notes.pdf", vec![])])
        .unwrap();
    let accepted_at = f
        .store
        .read_after(&id, 0)
        .unwrap()
        .last()
        .unwrap()
        .at
        .clone();
    f.store.append(&id, vec![delivered_input("in-1")]).unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    let at = || -> String {
        lock(&f.index.write)
            .query_row("SELECT created_at FROM documents", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(at(), accepted_at);
    f.index.rebuild(f.store.inner().as_ref()).unwrap();
    assert_eq!(at(), accepted_at, "also from the log");
}

#[test]
fn documents_of_a_thread_an_older_build_purged_are_removed() {
    let f = open();
    let id = ThreadId::from("purged");
    f.store.create(&id, base_created("Quiet title")).unwrap();
    f.store
        .append(
            &id,
            vec![
                accepted("in-1", "see notes.pdf", vec![]),
                delivered_input("in-1"),
            ],
        )
        .unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    read_with(&f.index, "oldsecret");
    f.index.catch_up(f.store.inner().as_ref()).unwrap();
    assert_eq!(f.index.document_pieces(), 1, "a normal start keeps them");
    // An older build gives the thread its new epoch and leaves the tables it does not know.
    lock(&f.index.write)
        .execute("UPDATE threads SET epoch = 'after-purge'", [])
        .unwrap();
    super::queue::remove_orphans(&lock(&f.index.write)).unwrap();
    assert_eq!(f.index.document_pieces(), 0);
}

#[test]
fn a_document_query_without_time_costs_no_message_match() {
    let f = open();
    let id = ThreadId::from("slow");
    f.store.create(&id, base_created("Quiet title")).unwrap();
    f.store
        .append(
            &id,
            vec![
                accepted("in-1", "the walrus note", vec![]),
                delivered_input("in-1"),
            ],
        )
        .unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    {
        let mut conn = lock(&f.index.write);
        let tx = conn.transaction().unwrap();
        for n in 0..3000 {
            tx.execute(
                "INSERT INTO document_text (rowid, document, thread_id, message_id, run_id, role,
                   created_at, name, text) VALUES (?1, 1, 'slow', 'm', '', 'user',
                   '2099-01-01T00:00:00Z', 'w.pdf', 'walrus')",
                [i64::MAX - 5000 + n],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO document_search (rowid, text) VALUES (?1, 'walrus')",
                [i64::MAX - 5000 + n],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    // Interrupted at its first step.
    crate::search::query::NO_TIME_FOR_DOCUMENTS.set(true);
    let found = f.index.search(&SearchRequest {
        query: "walrus".into(),
        limit: 50,
        context: 1,
        ..SearchRequest::default()
    });
    crate::search::query::NO_TIME_FOR_DOCUMENTS.set(false);
    let found = found.unwrap();
    assert!(found.truncated);
    assert_eq!(found.matches[0].message_id.as_deref(), Some("in-1"));
    assert!(found.matches[0].context.is_some());
}

#[test]
fn documents_do_not_use_up_the_limits_of_messages() {
    let f = open();
    let old = ThreadId::from("old");
    f.store.create(&old, base_created("Quiet title")).unwrap();
    f.store
        .append(
            &old,
            vec![
                accepted("in-1", "the walrus note", vec![]),
                delivered_input("in-1"),
            ],
        )
        .unwrap();
    let busy = ThreadId::from("busy");
    f.store.create(&busy, base_created("Quiet title")).unwrap();
    assert!(f.index.wait_indexed(std::time::Duration::from_secs(10)));
    // More matching pieces than a search of messages may read.
    {
        let mut conn = lock(&f.index.write);
        let tx = conn.transaction().unwrap();
        for n in 0..2100 {
            tx.execute(
                "INSERT INTO document_text (rowid, document, thread_id, message_id, run_id, role,
                   created_at, name, text) VALUES (?1, 1, 'busy', 'm', '', 'user',
                   '2099-01-01T00:00:00Z', 'w.pdf', 'walrus')",
                [i64::MAX - 5000 + n],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO document_search (rowid, text) VALUES (?1, 'walrus')",
                [i64::MAX - 5000 + n],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let found = hits(&f.index, "walrus");
    let threads: Vec<&str> = found.iter().map(|m| m.thread_id.as_str()).collect();
    assert!(
        threads.contains(&"old") && threads.contains(&"busy"),
        "{threads:?}"
    );
}

#[test]
fn an_index_from_before_documents_queues_them_once() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::from("before");
    {
        let (lane, _) = LaneAStore::open(dir.path()).unwrap();
        let index = SearchIndex::open(dir.path()).unwrap();
        let store = SearchingStore::new(Arc::new(lane), index.clone());
        index.catch_up(&store).unwrap();
        store.create(&id, base_created("Quiet title")).unwrap();
        store
            .append(
                &id,
                vec![
                    accepted("in-1", "see old.pdf", vec![]),
                    delivered_input("in-1"),
                ],
            )
            .unwrap();
        assert!(index.wait_indexed(std::time::Duration::from_secs(10)));
        lock(&index.write)
            .execute_batch(
                "DROP TABLE documents; DROP TABLE document_text; DROP TABLE document_search;
                 DROP TABLE document_pairs; DELETE FROM meta WHERE key = 'documents_queued';",
            )
            .unwrap();
    }
    let (lane, _) = LaneAStore::open(dir.path()).unwrap();
    let index = SearchIndex::open(dir.path()).unwrap();
    assert!(index.is_complete(), "no message is indexed again");
    index.queue_all_earlier(&lane);
    assert_eq!(
        index.document_states("before"),
        [("file:old.pdf".to_owned(), 1)]
    );
    let marked: i64 = lock(&index.write)
        .query_row(
            "SELECT count(*) FROM meta WHERE key = 'documents_queued'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(marked, 1);
    let left: i64 = lock(&index.write)
        .query_row("SELECT count(*) FROM document_threads", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn a_wake_before_a_wait_is_not_lost_and_a_stop_ends_it() {
    let documents = Arc::new(Documents::default());
    documents.wake();
    documents.wait_for_work(None);
    let waiter = {
        let documents = documents.clone();
        std::thread::spawn(move || documents.wait_for_work(None))
    };
    documents.stop();
    waiter.join().unwrap();
}

#[test]
fn a_file_is_queued_once_per_message() {
    let f = open();
    let file = DocumentRef {
        source: "file:a.pdf".into(),
        name: "a.pdf".into(),
        format: DocumentFormat::Pdf,
    };
    let mut conn = lock(&f.index.write);
    let tx = conn.transaction().unwrap();
    let files = [file.clone(), file];
    for _ in 0..2 {
        enqueue(
            &tx,
            "t",
            "m",
            "",
            "user",
            "2026-01-01T00:00:00Z",
            &files,
            true,
        )
        .unwrap();
    }
    let rows: i64 = tx
        .query_row("SELECT count(*) FROM documents", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
}

/// Reading documents is work nobody asked for (2026-12-29): on an external volume it waits until macOS allows it, also
/// when only a link in the project leads there, and a disk that hangs keeps no more than one read of a document.
#[cfg(unix)]
#[test]
fn a_document_on_an_external_volume_waits_for_the_permission() {
    use super::helper::{Input, Outcome};
    use super::queue::open_named;
    use goat2_engine_api::external_volume::test_hooks::{Access, mount};
    use goat2_engine_api::fs_gate::{is_not_responding, test_hooks::stick};

    let f = open();
    let dir = tempfile::tempdir().unwrap();
    let (own, disk) = (dir.path().join("own"), dir.path().join("disk"));
    for folder in [&own, &disk] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("notes.pdf"), b"%PDF").unwrap();
    }
    std::os::unix::fs::symlink(&disk, own.join("linked")).unwrap();
    let thread = |id: &str, cwd: &std::path::Path| {
        let id = ThreadId::from(id);
        let mut created = base_created("Quiet title");
        created.engine.cwd = cwd.to_string_lossy().into_owned();
        f.store.create(&id, created).unwrap();
        id
    };
    let (on_own, on_disk) = (thread("own", &own), thread("disk", &disk));
    let read = |id: &ThreadId, path: &str| open_named(&f.store, id, path, &|| false);
    let waits = |answer| matches!(answer, Err(Outcome::Unavailable(_)));
    {
        let _mounted = mount(&disk, Access::Unknown);
        assert!(waits(read(&on_disk, "notes.pdf")));
        assert!(waits(read(&on_own, "linked/notes.pdf")));
        assert!(matches!(read(&on_own, "notes.pdf"), Ok(Input::File(_))));
    }
    let _mounted = mount(&disk, Access::Allowed);
    assert!(matches!(read(&on_disk, "notes.pdf"), Ok(Input::File(_))));
    let linked = stick(&own.join("linked"));
    assert!(waits(read(&on_own, "linked/notes.pdf")));
    assert_eq!(linked.entered(), 1);
    assert!(!is_not_responding(&own), "the thread's own folder is fine");
    drop(linked);
    let stuck = stick(&disk);
    assert!(waits(read(&on_disk, "notes.pdf")));
    assert!(is_not_responding(&disk));
    assert!(waits(read(&on_disk, "notes.pdf")));
    assert_eq!(stuck.entered(), 1, "the second read was not started");
}
