//! Account admission frames recorded from Go `pen/` at `2b747c0bf5`, after the kind 0x04 Noise handshake.
//! Go's member frames can replay verbatim. A member draws a fresh offer nonce, so replaying Go's joiner
//! verifies its original card and then signs a fresh card over the live offer with the recorded synthetic identity.

use std::time::Duration;

use goat2_pen_net::conn::Link;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::lines::{Msg, encode_line};
use goat2_pen_proto::mesh::record::{Account as MeshAccount, Card, LoginKey};
use goat2_pen_proto::mesh::set::from_join;
use goat2_pen_proto::strictjson;
use goat2_pen_proto::wire::ChannelTag;
use serde_json::Value;
use tokio::time::Instant;

use super::super::join::account_join;
use super::super::protocol::serve_account;
use super::super::store::{AccountStore as _, Lines};
use super::fixture::*;

fn recordings() -> Value {
    serde_json::from_str(include_str!(
        "../../../../tests/go_recorded/account_admission_frames.json"
    ))
    .unwrap()
}

fn frame(case: &Value, index: usize) -> &[u8] {
    case["frames"][index]["line"].as_str().unwrap().as_bytes()
}

fn setup(case: &Value) -> Value {
    serde_json::from_slice(frame(case, 0)).unwrap()
}

fn parse_assertion(setup: &Value) -> strictjson::Value {
    strictjson::parse(&serde_json::to_vec(&setup["assertion"]).unwrap()).unwrap()
}

#[tokio::test]
async fn go_serve_account_admits_and_queues_this_initiator() {
    let recording = recordings();
    assert_eq!(recording["member"].as_array().unwrap().len(), 2);
    for (case, locked) in recording["member"]
        .as_array()
        .unwrap()
        .iter()
        .zip([false, true])
    {
        let b = ident(2);
        let (rust, replay_peer) = link_pair();
        let setup = setup(case);
        let raw = parse_assertion(&setup);
        let result = &case["result"];
        assert_eq!(case["locked"], locked);
        assert_eq!(result["err"], "");
        let deadline = Instant::now() + Duration::from_secs(30);
        let replay = async {
            let sent = Msg::from_bytes(&replay_peer.recv().await.unwrap()).unwrap();
            assert_eq!(sent.t, "assertion");
            assert_eq!(sent.assertion, Some(raw.clone()));
            replay_peer.send(frame(case, 1)).await.unwrap();
            let sent = Msg::from_bytes(&replay_peer.recv().await.unwrap()).unwrap();
            assert_eq!(sent.t, "card");
            let mut card = sent.card.unwrap();
            card.verify(ChannelTag::Release).unwrap();
            let offer = Msg::from_bytes(frame(case, 1)).unwrap();
            assert_eq!(
                (
                    card.c.mesh.as_str(),
                    card.c.inviter.as_str(),
                    card.c.nonce.as_str()
                ),
                (
                    offer.mesh.as_str(),
                    offer.inviter.as_str(),
                    offer.nonce.as_str()
                )
            );
            assert_eq!(card.c.sign_pub, b.sign_pub_b64());
            assert_eq!(card.c.noise_pub, b.noise_pub_b64());
            for remaining in &case["frames"].as_array().unwrap()[2..] {
                replay_peer
                    .send(remaining["line"].as_str().unwrap().as_bytes())
                    .await
                    .unwrap();
            }
        };
        let (out, ()) = tokio::time::timeout_at(deadline, async {
            tokio::join!(
                account_join(&rust, &b, ChannelTag::Release, "node-b", &raw, deadline),
                replay
            )
        })
        .await
        .unwrap();
        let out = out.unwrap();
        if locked {
            assert_eq!(
                (out.queued_id.as_str(), out.queued_by.as_str()),
                ("GOQUEUED", "go-member")
            );
            assert_eq!(result["queued"], out.queued_id);
        } else {
            assert_eq!(out.mesh_id, setup["meshId"]);
            let mut set = from_join(ChannelTag::Release, &out.mesh_id, &out.records).unwrap();
            let member = set.view().members.get(&b.sign_pub_b64()).unwrap();
            assert_eq!(
                (
                    member.name.as_str(),
                    member.via.as_str(),
                    member.email.as_str()
                ),
                ("node-b", "google", EMAIL)
            );
            assert_eq!(result["admitted"], member.name);
            assert_eq!(result["via"], member.via);
        }
    }
}

fn member(setup: &Value, locked: bool, at: i64) -> Fx {
    Fx::new(Setup {
        at,
        unlocked: !locked,
        binding: Some(MeshAccount {
            login_url: LOGIN.into(),
            login_key: LoginKey {
                kid: setup["kid"].as_str().unwrap().into(),
                pub_key: setup["pub"].as_str().unwrap().into(),
            },
            sub: SUB.into(),
            account_id: String::new(),
            provider: String::new(),
        }),
        ..Setup::default()
    })
}

#[tokio::test]
async fn go_account_join_is_admitted_and_queued_by_this_member() {
    let recording = recordings();
    let at = recording["at"].as_i64().unwrap();
    assert_eq!(recording["joiner"].as_array().unwrap().len(), 2);
    for (case, locked) in recording["joiner"]
        .as_array()
        .unwrap()
        .iter()
        .zip([false, true])
    {
        assert_eq!(case["locked"], locked);
        let setup = setup(case);
        let result = &case["result"];
        assert_eq!(result["err"], "");
        let joiner = PenIdentity::from_seeds([71; 32], [71; 32]).unwrap();
        assert_eq!(joiner.sign_pub_b64(), setup["signPub"]);
        assert_eq!(joiner.noise_pub_b64(), setup["noisePub"]);

        let fx = member(&setup, locked, at);
        let service = fx.acct.admission_for(None, "", joiner.noise_pub_b64());
        let (rust, replay_peer) = link_pair();
        let deadline = Instant::now() + Duration::from_secs(30);

        let replay = async {
            replay_peer.send(frame(case, 1)).await.unwrap();
            let mut lines = Lines::new(&replay_peer, deadline);
            let offer = lines.read().await.unwrap();
            assert_eq!(offer.t, "offer");
            assert_eq!(offer.mesh, fx.store.mesh_id());
            assert_eq!(offer.inviter, ident(1).node_id());
            let recorded = Msg::from_bytes(frame(case, 2)).unwrap();
            assert_eq!(recorded.t, "card");
            let mut card = recorded.card.unwrap();
            card.verify(ChannelTag::Release).unwrap();
            assert_eq!(card.c.sign_pub, joiner.sign_pub_b64());
            assert_eq!(card.c.noise_pub, joiner.noise_pub_b64());
            assert_eq!(card.c.inviter, offer.inviter);
            assert_eq!(card.c.mesh, result["mesh"]);
            let card = Card::make(
                &joiner,
                ChannelTag::Release,
                &offer.mesh,
                &offer.inviter,
                &offer.nonce,
                &card.c.name,
            )
            .unwrap();
            for bytes in encode_line(&Msg {
                t: "card".into(),
                card: Some(card),
                ..Msg::default()
            })
            .unwrap()
            {
                replay_peer.send(&bytes).await.unwrap();
            }
            if locked {
                let line = lines.read().await.unwrap();
                assert_eq!(line.t, "queued");
                assert_eq!(line.member, result["queuedBy"]);
                assert_eq!(line.id, result["queued"]);
                return line.id;
            }
            let mut records = Vec::new();
            loop {
                let line = lines.read().await.unwrap();
                match line.t.as_str() {
                    "records" => records.extend(line.records.unwrap().into_iter().flatten()),
                    "done" => {
                        assert_eq!(line.mesh, fx.store.mesh_id());
                        break;
                    }
                    t => panic!("unexpected admission frame {t}"),
                }
            }
            assert_eq!(records.len(), result["records"].as_u64().unwrap() as usize);
            assert_eq!(records.len(), fx.set().len());
            let mut set = from_join(ChannelTag::Release, &offer.mesh, &records).unwrap();
            assert_eq!(
                set.view().members[&joiner.sign_pub_b64()].name,
                result["member"]
            );
            String::new()
        };
        let (res, queued_id) = tokio::join!(
            serve_account(&rust, joiner.noise_pub(), &service, deadline),
            replay
        );
        let res = res.unwrap();
        if locked {
            assert!(res.admitted.is_none());
            assert_eq!(res.queued_id, queued_id);
            assert_eq!(fx.acct.admission.pending.all(at).len(), 1);
        } else {
            assert_eq!(res.admitted.unwrap().name, "go-joiner");
            assert!(fx.store.view().members.contains_key(&joiner.sign_pub_b64()));
        }

        // Run both complete Rust peers as well, on the same recorded signed assertion and clock.
        let fx = member(&setup, locked, at);
        let service = fx.acct.admission_for(None, "", joiner.noise_pub_b64());
        let (m, j) = link_pair();
        let assertion = parse_assertion(&setup);
        let deadline = Instant::now() + Duration::from_secs(30);
        let (served, joined) = tokio::join!(
            serve_account(&m, joiner.noise_pub(), &service, deadline),
            account_join(
                &j,
                &joiner,
                ChannelTag::Release,
                "go-joiner",
                &assertion,
                deadline
            )
        );
        let (served, joined) = (served.unwrap(), joined.unwrap());
        if locked {
            assert_eq!(joined.queued_id, served.queued_id);
            assert_eq!(joined.queued_by, "node-a");
        } else {
            assert_eq!(joined.mesh_id, fx.store.mesh_id());
            assert_eq!(joined.records.len(), fx.set().len());
            assert_eq!(served.admitted.unwrap().name, "go-joiner");
        }
    }
}
