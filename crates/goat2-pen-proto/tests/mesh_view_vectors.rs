//! T0 for lane P1-B: replays Go's seeded mesh corpus (`pen/conformance-vectors/host/mesh-view.json`, at least 500
//! record sets with forks, revokes, epochs, shares, owners, accounts, locks, opaque and malformed records) through the
//! Rust port and compares every outcome with Go's, the views byte for byte.

use goat2_pen_proto::mesh::record::Record;
use goat2_pen_proto::mesh::set::RecordSet;
use goat2_pen_proto::mesh::view::{View, compute};
use goat2_pen_proto::strictjson::{self, Value};
use goat2_pen_proto::wire::ChannelTag;

const VECTORS: &str = include_str!("../../../pen/conformance-vectors/host/mesh-view.json");

fn s(v: &Value, k: &str) -> String {
    match v {
        Value::Object(m) => match m.iter().find(|(n, _)| n == k) {
            Some((_, Value::String(x))) => x.clone(),
            other => panic!("{k}: {other:?}"),
        },
        _ => panic!("not an object"),
    }
}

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

fn arr(v: &Value) -> &[Value] {
    match v {
        Value::Array(a) => a,
        Value::Null => &[],
        other => panic!("not an array: {other:?}"),
    }
}

fn b(v: &Value, k: &str) -> bool {
    match v {
        Value::Object(m) => matches!(m.iter().find(|(n, _)| n == k), Some((_, Value::Bool(true)))),
        _ => false,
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

/// The comparable view form the Go generator writes (`meshViewJSON`).
fn view_json(v: &View) -> String {
    let effective: Vec<String> = v
        .order
        .iter()
        .filter(|h| v.effective.contains(*h))
        .cloned()
        .collect();
    let out = Value::Object(vec![
        ("meshId".into(), Value::str(&v.mesh_id)),
        (
            "members".into(),
            Value::Array(v.sorted_members().iter().map(|m| m.to_value()).collect()),
        ),
        (
            "revoked".into(),
            Value::Array(v.sorted_revoked().iter().map(|m| m.to_value()).collect()),
        ),
        ("order".into(), Value::strings(Some(&v.order))),
        ("effective".into(), Value::strings(Some(&effective))),
        (
            "account".into(),
            v.account.as_ref().map_or(Value::Null, |a| a.to_value()),
        ),
        ("locked".into(), Value::Bool(v.locked)),
        ("explicitLock".into(), Value::Bool(v.explicit_lock)),
        (
            "owner".into(),
            v.owner.as_ref().map_or(Value::Null, |o| o.to_value()),
        ),
    ]);
    String::from_utf8(strictjson::encode(&out)).expect("utf8")
}

#[test]
fn rust_matches_go_on_every_seeded_record_set() {
    let file = strictjson::parse(VECTORS.as_bytes()).expect("vector file");
    let cases = arr(get(&file, "cases"));
    assert!(cases.len() >= 500, "{} cases", cases.len());
    let mut records_checked = 0;
    for c in cases {
        let name = s(c, "name");
        let ch = if s(c, "channel") == "dev" {
            ChannelTag::Dev
        } else {
            ChannelTag::Release
        };
        let mesh_id = s(c, "meshId");
        let wires = strs(get(c, "records"));
        let expect = arr(get(c, "verify"));
        assert_eq!(wires.len(), expect.len(), "{name}");
        let mut decoded: Vec<Option<Record>> = Vec::new();
        let mut verified: Vec<Record> = Vec::new();
        for (i, (w, e)) in wires.iter().zip(expect).enumerate() {
            let r = strictjson::parse(w.as_bytes())
                .ok()
                .and_then(|v| Record::from_value(&v).ok());
            assert_eq!(
                r.is_some(),
                b(e, "decoded"),
                "{name} record {i} decode: {w}"
            );
            if let Some(r) = &r {
                let mut probe = Record::new(r.body.clone(), r.sig.clone());
                let res = probe.verify(ch);
                assert_eq!(
                    res.is_ok(),
                    b(e, "ok"),
                    "{name} record {i} verify ({res:?}): {}",
                    String::from_utf8_lossy(&r.body)
                );
                if res.is_ok() {
                    assert_eq!(probe.opaque, b(e, "opaque"), "{name} record {i} opaque");
                    verified.push(probe);
                }
            }
            decoded.push(r);
            records_checked += 1;
        }
        let store = get(c, "store");
        let refs: Vec<&Record> = verified.iter().collect();
        let computed = view_json(&compute(&mesh_id, &refs));
        let want_compute = s(c, "compute");
        let want_compute = if want_compute == "store" {
            s(store, "view")
        } else {
            want_compute
        };
        assert_eq!(computed, want_compute, "{name} compute");

        let mut set = RecordSet::new(ch, &mesh_id);
        let added = arr(get(store, "added"));
        let full = arr(get(store, "full"));
        for (bi, batch) in arr(get(c, "batches")).iter().enumerate() {
            let input: Vec<Record> = arr(batch)
                .iter()
                .map(|j| {
                    let j = j.as_u64().expect("index") as usize;
                    let r = decoded[j].as_ref().expect("batches hold decoded records");
                    Record::new(r.body.clone(), r.sig.clone())
                })
                .collect();
            let merged = set.merge(&input);
            let got: Vec<String> = merged.added.iter().map(|r| r.hash.clone()).collect();
            assert_eq!(got, strs(&added[bi]), "{name} batch {bi} added");
            assert_eq!(
                merged.full,
                full[bi] == Value::Bool(true),
                "{name} batch {bi} full"
            );
        }
        assert_eq!(set.shares, b(store, "shares"), "{name} shares");
        let recs: Vec<String> = set.records().iter().map(|r| r.hash.clone()).collect();
        assert_eq!(recs, strs(get(store, "records")), "{name} records");
        if let Some(found) = set.records().iter().find(|r| r.b.typ == "found") {
            assert_eq!(
                Value::int(found.b.v),
                *get(store, "version"),
                "{name} version"
            );
        }
        assert_eq!(set.bare(), strs(get(store, "bare")), "{name} bare");
        assert_eq!(view_json(set.view()), s(store, "view"), "{name} store view");
    }
    assert!(records_checked > 3000, "{records_checked} records");
}
