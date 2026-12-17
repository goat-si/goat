//! T0 for lane P1-B: Go's protocol vectors `pen/protocol/vectors/mesh.json` (cards, records, the canonical order and a
//! view with forks and a compromised revoke) and `owner.json` (shared-epoch owner records, the winner under both
//! arrival orders, singleton compaction and owner field validation), replayed through the Rust port.

use goat2_pen_proto::mesh::record::{Card, Record};
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_proto::mesh::view::compute;
use goat2_pen_proto::strictjson::{self, Value};
use goat2_pen_proto::wire::ChannelTag;

const MESH: &str = include_str!("../../../pen/protocol/vectors/mesh.json");
const OWNER: &str = include_str!("../../../pen/protocol/vectors/owner.json");

fn get<'a>(v: &'a Value, k: &str) -> &'a Value {
    match v {
        Value::Object(m) => {
            &m.iter()
                .find(|(n, _)| n == k)
                .unwrap_or_else(|| panic!("missing {k}"))
                .1
        }
        _ => panic!("not an object"),
    }
}

fn s(v: &Value, k: &str) -> String {
    match get(v, k) {
        Value::String(x) => x.clone(),
        other => panic!("{k}: {other:?}"),
    }
}

fn arr(v: &Value) -> &[Value] {
    match v {
        Value::Array(a) => a,
        Value::Null => &[],
        other => panic!("not an array: {other:?}"),
    }
}

fn strs(v: &Value) -> Vec<String> {
    arr(v)
        .iter()
        .map(|x| match x {
            Value::String(s) => s.clone(),
            other => panic!("not a string: {other:?}"),
        })
        .collect()
}

fn verified(v: &Value) -> Record {
    let mut r = Record::from_value(v).expect("wire record");
    r.verify(ChannelTag::Release).expect("verify");
    r
}

#[test]
fn mesh_json_card_record_and_view() {
    let f = strictjson::parse(MESH.as_bytes()).expect("mesh.json");
    let mut card = Card::from_value(get(&f, "card")).expect("card");
    card.verify(ChannelTag::Release).expect("card verifies");
    assert_eq!(card.body, s(&f, "cardBody").into_bytes());
    let rec = verified(get(&f, "record"));
    assert_eq!(rec.body, s(&f, "recordBody").into_bytes());
    assert_eq!(rec.hash, s(&f, "recordHash"));
    let mesh_id = s(&f, "meshId");
    assert_eq!(goat2_pen_proto::mesh::record::mesh_id_of(&rec), mesh_id);

    let view = get(&f, "view");
    let arrival: Vec<Record> = arr(get(view, "arrival")).iter().map(verified).collect();
    let refs: Vec<&Record> = arrival.iter().collect();
    let v = compute(&mesh_id, &refs);
    assert_eq!(v.order, strs(get(view, "order")));
    let effective: Vec<String> = v
        .order
        .iter()
        .filter(|h| v.effective.contains(*h))
        .cloned()
        .collect();
    assert_eq!(effective, strs(get(view, "effective")));
    let members: Vec<Vec<u8>> = v
        .sorted_members()
        .iter()
        .map(|m| strictjson::encode(&m.to_value()))
        .collect();
    let want: Vec<Vec<u8>> = arr(get(view, "members"))
        .iter()
        .map(strictjson::encode)
        .collect();
    assert_eq!(members, want);
    let mut revoked: Vec<String> = v.revoked.keys().cloned().collect();
    let mut want_revoked = strs(get(view, "revoked"));
    revoked.sort();
    want_revoked.sort();
    assert_eq!(revoked, want_revoked);
}

fn shared_set(mesh_id: &str) -> RecordSet {
    let mut s = RecordSet::new(ChannelTag::Release, mesh_id);
    s.shares = true; // Go's SetLineageShares
    s
}

#[test]
fn owner_json_winner_compaction_and_validation() {
    let f = strictjson::parse(OWNER.as_bytes()).expect("owner.json");
    let mesh_id = s(&f, "meshId");
    let found = verified(get(&f, "found"));
    assert_eq!(
        (found.b.v, found.body.clone(), found.hash.clone()),
        (2, s(&f, "foundBody").into_bytes(), s(&f, "foundHash"))
    );
    let owner = verified(get(&f, "ownerRecord"));
    assert_eq!(
        (owner.b.v, owner.body.clone(), owner.hash.clone()),
        (
            2,
            s(&f, "ownerRecordBody").into_bytes(),
            s(&f, "ownerRecordHash")
        )
    );
    for a in arr(get(&f, "admits")) {
        assert_eq!(verified(a).b.v, 2);
    }
    let cases = arr(get(&f, "cases"));
    assert_eq!(cases.len(), 3);
    for c in cases {
        let name = s(c, "name");
        let arrival: Vec<Record> = arr(get(c, "arrival")).iter().map(verified).collect();
        let mut reversed = arrival.clone();
        reversed.reverse();
        for order in [arrival, reversed] {
            let mut set = shared_set(&mesh_id);
            assert!(!set.merge(&order).full, "{name}");
            let got = set
                .view()
                .owner
                .clone()
                .map(|o| strictjson::encode(&o.to_value()));
            assert_eq!(
                got,
                Some(strictjson::encode(get(c, "winner"))),
                "{name} winner"
            );
            let mut kept: Vec<String> = set.records().iter().map(|r| r.hash.clone()).collect();
            kept.sort();
            assert_eq!(kept, strs(get(c, "keptHashes")), "{name} kept");
            let owners: Vec<String> = set
                .records()
                .iter()
                .filter(|r| r.b.typ == "owner")
                .map(|r| r.hash.clone())
                .collect();
            assert_eq!(
                owners,
                vec![s(get(c, "winner"), "recordHash")],
                "{name} one owner kept"
            );
        }
    }
    let validation = arr(get(&f, "validationCases"));
    assert!(!validation.is_empty());
    for vc in validation {
        let name = s(vc, "name");
        let mut r = Record::from_value(get(vc, "record")).expect("wire");
        assert_eq!(r.body, s(vc, "body").into_bytes(), "{name}");
        let accept = *get(vc, "accept") == Value::Bool(true);
        assert_eq!(r.verify(ChannelTag::Release).is_ok(), accept, "{name}");
        if accept {
            let mut set = shared_set(&mesh_id);
            assert!(!set.merge(&[found.clone(), r]).full, "{name}");
            let got = set
                .view()
                .owner
                .clone()
                .map(|o| strictjson::encode(&o.to_value()));
            assert_eq!(
                got,
                Some(strictjson::encode(get(vc, "owner"))),
                "{name} owner"
            );
        }
    }
}
