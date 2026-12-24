use super::*;

#[test]
fn only_a_live_handle_counts_as_an_answer_in_progress() {
    let name = "secret-request-answer-slot-test";
    // What two answers ending together can leave: an entry nobody holds.
    answer_slots()
        .lock()
        .unwrap()
        .insert(name.to_owned(), Arc::default());
    assert!(!AnswerSlot::is_taken(name));

    let first = AnswerSlot::take(name.to_owned());
    let second = AnswerSlot::take(name.to_owned());
    assert!(AnswerSlot::is_taken(name));
    drop(first);
    assert!(AnswerSlot::is_taken(name));
    drop(second);
    assert!(!AnswerSlot::is_taken(name));
    assert!(!answer_slots().lock().unwrap().contains_key(name));
}
