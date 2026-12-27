//! Go interop of the kind 0x04 protocol: Go's own `mesh.ServeAccount` (a member founded and bound to a `logintest`
//! login key) against this part's `account_join`, and Go's `mesh.AccountJoin` (with an assertion its `logintest`
//! issued) against this part's `serve_account`, admitted and queued. The two ends talk over the child's stdin (to Go)
//! and fd 3 (from Go), one length-prefixed frame per link message; a frame of length 0xFFFFFFFF is a close with its
//! 2-byte code. Go's first frame on fd 3 is its setup (the assertion, the binding), awaited before any deadline.
//!
//! The oracle is `pen/internal/mesh`'s external tests with one file added through `go test -overlay`, built into the
//! cargo target's `tmp` folder and run with a cleared environment and a scratch `HOME`; it exits on its own and is
//! killed when dropped.
#![cfg(unix)]

use std::os::fd::FromRawFd as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::conn::{Link, LinkError, close_code};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::{
    Account as MeshAccount, LoginKey, RecordFields, TYPE_ACCOUNT, TYPE_LOCK,
};
use goat2_pen_proto::mesh::set::from_join;
use goat2_pen_proto::strictjson;
use goat2_pen_proto::wire::ChannelTag;
use serde_json::{Value as J, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{Mutex, mpsc};
use tokio::time::Instant;

use super::super::join::account_join;
use super::super::protocol::serve_account;
use super::super::store::AccountStore as _;
use super::fixture::*;

const ORACLE: &str = r#"package mesh_test

import (
	"bufio"
	"bytes"
	"crypto/rand"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/relay"
)

type p2gLink struct {
	r *bufio.Reader
	w *os.File
}

func (l *p2gLink) Send(p []byte) error {
	b := binary.BigEndian.AppendUint32(nil, uint32(len(p)))
	_, err := l.w.Write(append(b, p...))
	return err
}

func (l *p2gLink) Recv(ctx context.Context) ([]byte, error) {
	var h [4]byte
	if _, err := io.ReadFull(l.r, h[:]); err != nil {
		return nil, err
	}
	n := binary.BigEndian.Uint32(h[:])
	if n == 0xFFFFFFFF {
		var c [2]byte
		io.ReadFull(l.r, c[:])
		return nil, &relay.CloseError{Code: binary.BigEndian.Uint16(c[:])}
	}
	b := make([]byte, n)
	_, err := io.ReadFull(l.r, b)
	return b, err
}

func (l *p2gLink) Close(code uint16) error {
	b := binary.BigEndian.AppendUint32(nil, 0xFFFFFFFF)
	_, err := l.w.Write(binary.BigEndian.AppendUint16(b, code))
	return err
}

var recordingTime = time.Unix(1782000000, 0)

func p2gCheck(raw json.RawMessage, v *mesh.View) (mesh.Claim, error) {
	if v.Account == nil {
		return mesh.Claim{}, errors.New("this mesh is not bound to a Google account")
	}
	var a login.Assertion
	if err := json.Unmarshal(raw, &a); err != nil {
		return mesh.Claim{}, errors.New("malformed assertion")
	}
	b := login.Binding{LoginURL: v.Account.LoginURL, Key: login.Key{Kid: v.Account.LoginKey.Kid, Pub: v.Account.LoginKey.Pub}, Sub: v.Account.Sub}
	if err := a.Check(b, recordingTime); err != nil {
		return mesh.Claim{}, err
	}
	return mesh.Claim{SignPub: a.A.SignPub, NoisePub: a.A.NoisePub, Email: a.A.Email, Sub: a.A.Sub, Hash: a.Hash(), Kid: b.Key.Kid, Issuer: b.LoginURL}, nil
}

func TestP2GInterop(t *testing.T) {
	out := os.Getenv("P2G_OUT")
	rand.Reader = bytes.NewReader(bytes.Repeat([]byte{71}, 1024))
	l := &p2gLink{r: bufio.NewReader(os.Stdin), w: os.NewFile(3, "fd3")}
	lt := logintest.New()
	lt.URL = "https://login.example"
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	res := map[string]any{}
	switch os.Getenv("P2G_MODE") {
	case "member":
		id, _ := ident.Generate(nil)
		s, err := mesh.Found(nil, id, "go-member", recordingTime.Add(-10*time.Second).UnixMilli())
		if err != nil {
			t.Fatal(err)
		}
		k := lt.Key()
		if _, err := s.Append(id, mesh.TypeAccount, recordingTime.Add(-9*time.Second).UnixMilli(), mesh.Fields{Bind: &mesh.Account{LoginURL: lt.URL, LoginKey: mesh.LoginKey(k), Sub: "1001"}}); err != nil {
			t.Fatal(err)
		}
		if os.Getenv("P2G_LOCKED") == "" {
			if _, err := s.Append(id, mesh.TypeLock, recordingTime.Add(-8*time.Second).UnixMilli(), mesh.Fields{On: false}); err != nil {
				t.Fatal(err)
			}
		}
		sp, _ := ident.B64.DecodeString(os.Getenv("P2G_SIGN"))
		np, _ := ident.B64.DecodeString(os.Getenv("P2G_NOISE"))
		a := lt.Issue("1001", "a@example.com", sp, np, recordingTime)
		setup, _ := json.Marshal(map[string]any{"assertion": a, "meshId": s.MeshID})
		l.Send(setup)
		rand.Reader = bytes.NewReader(bytes.Repeat([]byte{73}, 1024))
		r, err := mesh.ServeAccount(ctx, l, np, mesh.AccountAdmission{
			ID: id, Store: s, Now: func() time.Time { return recordingTime }, Check: p2gCheck,
			Queue: func(c *mesh.Card, cl mesh.Claim) (string, error) { return "GOQUEUED", nil },
		})
		res["err"] = ""
		if err != nil {
			res["err"] = err.Error()
		}
		if r.Admitted != nil {
			res["admitted"] = r.Admitted.Name
			res["via"] = r.Admitted.Via
		}
		res["queued"] = r.QueuedID
	case "joiner":
		id, _ := ident.Generate(nil)
		a := lt.Issue("1001", "a@example.com", id.SignPub, id.NoisePub, recordingTime)
		raw, _ := json.Marshal(a)
		k := lt.Key()
		setup, _ := json.Marshal(map[string]any{"assertion": a, "kid": k.Kid, "pub": k.Pub, "noisePub": ident.B64.EncodeToString(id.NoisePub), "signPub": ident.B64.EncodeToString(id.SignPub)})
		l.Send(setup)
		o, err := mesh.AccountJoin(ctx, l, id, "go-joiner", raw)
		res["err"] = ""
		if err != nil {
			res["err"] = err.Error()
		}
		res["records"] = len(o.Records)
		res["mesh"] = o.MeshID
		res["queued"] = o.QueuedID
		res["queuedBy"] = o.QueuedBy
		if len(o.Records) > 0 {
			st, err := mesh.FromJoin(nil, o.MeshID, o.Records)
			if err != nil {
				res["err"] = err.Error()
			} else if m, ok := st.View().Members[ident.B64.EncodeToString(id.SignPub)]; ok {
				res["member"] = m.Name
			}
		}
	}
	enc, _ := json.Marshal(res)
	if err := os.WriteFile(filepath.Join(out, "result.json"), enc, 0o600); err != nil {
		t.Fatal(err)
	}
}
"#;

fn target_tmp() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .nth(3)
        .unwrap()
        .join("tmp")
        .join("p2g-admission")
}

fn build_oracle() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT.get_or_init(build).clone()
}

fn build() -> PathBuf {
    let pen = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../pen")
        .canonicalize()
        .unwrap();
    let dir = target_tmp();
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("zz_p2g_interop_test.go");
    std::fs::write(&src, ORACLE).unwrap();
    let overlay = dir.join("overlay-mesh.json");
    let target = pen.join("internal/mesh/zz_p2g_interop_test.go");
    std::fs::write(
        &overlay,
        serde_json::to_vec(&json!({"Replace": {target.to_str().unwrap(): src.to_str().unwrap()}}))
            .unwrap(),
    )
    .unwrap();
    let bin = dir.join("mesh-interop.test");
    let mut cmd = std::process::Command::new("go");
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    let ok = cmd
        .current_dir(&pen)
        .args(["test", "-c", "-overlay"])
        .arg(&overlay)
        .arg("-o")
        .arg(&bin)
        .arg("./internal/mesh")
        .status()
        .expect("go is required")
        .success();
    assert!(ok, "the Go interop oracle did not build");
    bin
}

/// The Go child's link: frames to its stdin, frames from its fd 3 (read by a task, so a dropped receive loses nothing).
struct ChildLink {
    stdin: Mutex<Option<tokio::process::ChildStdin>>,
    rx: Mutex<mpsc::UnboundedReceiver<Result<Vec<u8>, LinkError>>>,
    frames: Mutex<Vec<J>>,
}

impl Link for ChildLink {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            let mut g = self.stdin.lock().await;
            let w = g.as_mut().ok_or(LinkError::closed(close_code::NORMAL))?;
            let mut f = u32::try_from(p.len()).unwrap().to_be_bytes().to_vec();
            f.extend_from_slice(p);
            w.write_all(&f)
                .await
                .map_err(|_| LinkError::closed(close_code::ABNORMAL))
        })
    }
    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(async move {
            let frame = self
                .rx
                .lock()
                .await
                .recv()
                .await
                .unwrap_or(Err(LinkError::closed(close_code::ABNORMAL)));
            self.frames.lock().await.push(match &frame {
                Ok(bytes) => json!({"line": std::str::from_utf8(bytes).unwrap()}),
                Err(error) => json!({"close": error.code()}),
            });
            frame
        })
    }
    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let Some(mut w) = self.stdin.lock().await.take() {
                let mut f = 0xFFFF_FFFFu32.to_be_bytes().to_vec();
                f.extend_from_slice(&code.to_be_bytes());
                let _ = w.write_all(&f).await;
            }
        })
    }
}

/// The Go child, killed if it is still there when dropped.
struct GoChild {
    child: tokio::process::Child,
    out: tempfile::TempDir,
}

/// Starts the oracle in `mode`; its link, and its setup frame (awaited before any deadline of the test).
async fn start(bin: &Path, mode: &str, env: &[(&str, String)]) -> (GoChild, Arc<ChildLink>, J) {
    let out = tempfile::Builder::new()
        .prefix("p2g-interop-")
        .tempdir()
        .unwrap();
    let home = out.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut fds = [0i32; 2];
    // SAFETY: fds holds two descriptors for pipe to fill.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let (r, w) = (fds[0], fds[1]);
    // SAFETY: r is this test's read end; the child must not inherit it.
    unsafe { libc::fcntl(r, libc::F_SETFD, libc::FD_CLOEXEC) };
    let mut cmd = tokio::process::Command::new(bin);
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", &home)
        .env("P2G_MODE", mode)
        .env("P2G_OUT", out.path())
        .args(["-test.run", "^TestP2GInterop$", "-test.count", "1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    for (k, v) in env {
        cmd.env(k, v);
    }
    // SAFETY: only async-signal-safe calls between fork and exec: the write end becomes fd 3.
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(w, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().unwrap();
    // SAFETY: the parent's copy of the write end, so EOF comes when the child is gone.
    unsafe { libc::close(w) };
    // SAFETY: r is a descriptor this function owns from here on.
    let mut from = tokio::fs::File::from_std(unsafe { std::fs::File::from_raw_fd(r) });
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let mut h = [0u8; 4];
            if from.read_exact(&mut h).await.is_err() {
                let _ = tx.send(Err(LinkError::closed(close_code::ABNORMAL)));
                return;
            }
            let n = u32::from_be_bytes(h);
            if n == 0xFFFF_FFFF {
                let mut c = [0u8; 2];
                let _ = from.read_exact(&mut c).await;
                let _ = tx.send(Err(LinkError::closed(u16::from_be_bytes(c))));
                return;
            }
            let mut b = vec![0u8; n as usize];
            if from.read_exact(&mut b).await.is_err() {
                let _ = tx.send(Err(LinkError::closed(close_code::ABNORMAL)));
                return;
            }
            if tx.send(Ok(b)).is_err() {
                return;
            }
        }
    });
    let link = Arc::new(ChildLink {
        stdin: Mutex::new(child.stdin.take()),
        rx: Mutex::new(rx),
        frames: Mutex::new(Vec::new()),
    });
    // The child's ready signal: its setup frame (bounded generously; no test deadline runs before it).
    let setup = tokio::time::timeout(Duration::from_secs(120), link.recv())
        .await
        .unwrap()
        .unwrap();
    let setup: J = serde_json::from_slice(&setup).unwrap();
    (GoChild { child, out }, link, setup)
}

impl GoChild {
    /// Waits for the child's own exit and reads its result.
    async fn result(mut self) -> J {
        let st = tokio::time::timeout(Duration::from_secs(60), self.child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(st.success(), "the Go oracle failed");
        serde_json::from_slice(&std::fs::read(self.out.path().join("result.json")).unwrap())
            .unwrap()
    }
}

fn assertion_value(setup: &J) -> goat2_pen_proto::strictjson::Value {
    strictjson::parse(&serde_json::to_vec(&setup["assertion"]).unwrap()).unwrap()
}

#[tokio::test]
async fn go_serve_account_admits_and_queues_this_initiator() {
    let bin = build_oracle();
    let mut cases = Vec::new();
    for locked in [false, true] {
        let b = ident(2);
        let mut env = vec![
            ("P2G_SIGN", b.sign_pub_b64()),
            ("P2G_NOISE", b.noise_pub_b64()),
        ];
        if locked {
            env.push(("P2G_LOCKED", "1".into()));
        }
        let (go, link, setup) = start(&bin, "member", &env).await;
        let raw = assertion_value(&setup);
        let deadline = Instant::now() + Duration::from_secs(30);
        let out = account_join(
            link.as_ref(),
            &b,
            ChannelTag::Release,
            "node-b",
            &raw,
            deadline,
        )
        .await
        .unwrap();
        link.close(close_code::NORMAL).await;
        let res = go.result().await;
        assert_eq!(res["err"], "", "{res}");
        cases.push(json!({"locked": locked, "frames": &*link.frames.lock().await, "result": res}));
        if locked {
            assert_eq!(
                (out.queued_id.as_str(), out.queued_by.as_str()),
                ("GOQUEUED", "go-member")
            );
            assert_eq!(res["queued"], "GOQUEUED");
        } else {
            assert_eq!(out.mesh_id, setup["meshId"].as_str().unwrap());
            let mut set = from_join(ChannelTag::Release, &out.mesh_id, &out.records).unwrap();
            let m = set.view().members.get(&b.sign_pub_b64()).cloned().unwrap();
            assert_eq!(
                (m.name.as_str(), m.via.as_str(), m.email.as_str()),
                ("node-b", "google", EMAIL)
            );
            assert_eq!(
                (res["admitted"].as_str(), res["via"].as_str()),
                (Some("node-b"), Some("google"))
            );
        }
    }
    save("member", cases);
}

fn save(mode: &str, cases: Vec<J>) {
    if let Some(path) = std::env::var_os("PEN_GO_RECORD") {
        let path = PathBuf::from(path).with_extension(format!("{mode}.json"));
        std::fs::write(path, serde_json::to_vec_pretty(&cases).unwrap()).unwrap();
    }
}

#[tokio::test]
async fn go_account_join_is_admitted_and_queued_by_this_member() {
    let bin = build_oracle();
    let mut cases = Vec::new();
    for locked in [false, true] {
        let (go, link, setup) = start(&bin, "joiner", &[]).await;
        let binding = MeshAccount {
            login_url: LOGIN.into(),
            login_key: LoginKey {
                kid: setup["kid"].as_str().unwrap().into(),
                pub_key: setup["pub"].as_str().unwrap().into(),
            },
            sub: SUB.into(),
            account_id: String::new(),
            provider: String::new(),
        };
        let fx = Fx::new(Setup {
            bound: false,
            unlocked: false,
            ..Setup::default()
        });
        fx.clock
            .store(1_782_000_000_000, std::sync::atomic::Ordering::SeqCst);
        fx.sign(
            TYPE_ACCOUNT,
            &RecordFields {
                bind: Some(binding),
                ..RecordFields::default()
            },
        );
        if !locked {
            fx.sign(TYPE_LOCK, &RecordFields::default());
        }
        let noise = b64::decode_key(setup["noisePub"].as_str().unwrap()).unwrap();
        let a = fx
            .acct
            .admission_for(None, "", setup["noisePub"].as_str().unwrap().to_owned());
        let res = serve_account(
            link.as_ref(),
            &noise,
            &a,
            Instant::now() + Duration::from_secs(30),
        )
        .await
        .unwrap();
        link.close(close_code::NORMAL).await;
        let r = go.result().await;
        assert_eq!(r["err"], "", "{r}");
        cases.push(json!({"locked": locked, "frames": &*link.frames.lock().await, "result": r}));
        let joiner = setup["signPub"].as_str().unwrap();
        if locked {
            assert!(res.admitted.is_none());
            assert_eq!(r["queued"].as_str().unwrap(), res.queued_id);
            assert_eq!(r["queuedBy"], "node-a");
            assert_eq!(fx.acct.admission.pending.all(fx.now()).len(), 1);
        } else {
            assert_eq!(res.admitted.unwrap().name, "go-joiner");
            assert!(fx.store.view().members.contains_key(joiner));
            assert_eq!(r["member"], "go-joiner");
            assert_eq!(r["records"].as_u64().unwrap() as usize, fx.set().len());
            assert_eq!(r["mesh"].as_str().unwrap(), fx.store.mesh_id());
        }
    }
    save("joiner", cases);
}
