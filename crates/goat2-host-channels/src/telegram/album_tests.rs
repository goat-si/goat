use serde_json::json;

use super::*;

fn message(id: i64, chat: i64, group: Option<&str>) -> TelegramUpdate {
    let mut message = json!({"message_id": id, "chat": {"id": chat, "type": "private"},
        "from": {"id": 7, "is_bot": false, "first_name": "Ann"}});
    if let Some(group) = group {
        message["media_group_id"] = json!(group);
    }
    serde_json::from_value(json!({"update_id": id, "message": message})).unwrap()
}

/// What may go on now, each as its update ids.
fn ready(albums: &mut AlbumCoalescer, now: Instant) -> Vec<Vec<i64>> {
    std::iter::from_fn(|| albums.next(now))
        .map(|update| {
            let later = update.album.iter().map(|part| part.update_id);
            std::iter::once(update.update_id).chain(later).collect()
        })
        .collect()
}

#[test]
fn an_album_goes_on_as_one_when_it_is_quiet() {
    let (mut albums, start) = (AlbumCoalescer::default(), Instant::now());
    let ms = |ms| start + Duration::from_millis(ms);
    albums.push(message(1, 5, Some("a")), start);
    albums.push(message(2, 5, Some("a")), ms(500));
    assert!(ready(&mut albums, ms(1_249)).is_empty());
    assert_eq!(ready(&mut albums, ms(1_250)), [[1, 2]]);
    assert!(albums.is_empty());
    assert_eq!(albums.offset_after(1), 3);
}

#[test]
fn an_album_that_keeps_growing_goes_on_after_its_limits() {
    let (mut albums, start) = (AlbumCoalescer::default(), Instant::now());
    let ms = |ms| start + Duration::from_millis(ms);
    for part in 0..5 {
        albums.push(message(part, 5, Some("slow")), ms(part as u64 * 600));
    }
    assert!(ready(&mut albums, ms(2_499)).is_empty());
    assert_eq!(ready(&mut albums, ms(2_500)), [[0, 1, 2, 3, 4]]);

    for part in 10..20 {
        albums.push(message(part, 5, Some("full")), start);
    }
    assert_eq!(ready(&mut albums, start), [(10..20).collect::<Vec<_>>()]);
}

#[test]
fn only_the_conversation_of_the_album_waits() {
    let (mut albums, start) = (AlbumCoalescer::default(), Instant::now());
    albums.push(message(1, 5, Some("a")), start);
    albums.push(message(2, 5, None), start);
    albums.push(message(3, 6, None), start);
    assert_eq!(ready(&mut albums, start), [[3]]);
    // Nothing before the album is given up at Telegram.
    assert_eq!(albums.offset_after(3), 1);
    // The next poll brings all of it again, and one more.
    for update in [
        message(1, 5, Some("a")),
        message(2, 5, None),
        message(3, 6, None),
    ] {
        albums.push(update, start);
    }
    albums.push(message(4, 6, None), start);
    assert_eq!(ready(&mut albums, start), [[4]]);
    assert_eq!(ready(&mut albums, start + QUIET), [[1], [2]]);
    assert_eq!(albums.offset_after(2), 5);
}

#[test]
fn albums_of_other_people_and_groups_stay_apart() {
    let (mut albums, start) = (AlbumCoalescer::default(), Instant::now());
    let mut other = message(3, 5, Some("a"));
    other.message.as_mut().unwrap().from.as_mut().unwrap().id = 8;
    for update in [message(1, 5, Some("a")), message(2, 5, Some("b")), other] {
        albums.push(update, start);
    }
    assert_eq!(ready(&mut albums, start + QUIET), [[1], [2], [3]]);
}

#[test]
fn single_messages_never_wait_and_confirm_one_by_one() {
    let (mut albums, start) = (AlbumCoalescer::default(), Instant::now());
    albums.push(message(1, 5, None), start);
    albums.push(message(9, 5, None), start);
    assert_eq!(albums.next(start).unwrap().update_id, 1);
    assert_eq!(albums.offset_after(1), 2);
    assert_eq!(albums.next(start).unwrap().update_id, 9);
    assert_eq!(albums.offset_after(9), 10);
}
