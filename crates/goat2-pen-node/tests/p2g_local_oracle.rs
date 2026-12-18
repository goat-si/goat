//! The Go daemon as the oracle of part `local`'s files and claim rules: a test file overlaid into
//! `pen/internal/daemon` (`go test -overlay`, so the tree stays untouched) writes `account_state.json`,
//! `entitlement.token` and `delete_intent.json` through the daemon's own `persist*` / `saveDeleteIntent`, reads files
//! back through `loadLocalAccountState`, and evaluates `computeEntitlementRefreshDelay`,
//! `decodeEntitlementTiming`, `entitlementAllowsRelay`, `EntitlementRefusesRelay` and
//! `decodeEntitlementEarlyAccess` on a table. Its answer must equal `tests/p2g_local_oracle.json` byte for byte; the
//! crate's unit tests (`account::local::claims`, `account::local::state`) check the Rust port against the same file,
//! so Go's bytes and Rust's bytes are proven equal both ways.
//!
//! Go runs with `GOEXPERIMENT=jsonv2`: `encoding/json` v1 on the v2 engine, Go 1.27's default and the wording
//! `account::client::godec` reproduces. CI's Go 1.26 (`pen/go.mod`) still defaults to the v1 engine, whose type
//! errors for a slice element or a nested member name another path (`Go struct field LocalAccountState.pushDeviceIds`
//! for `LocalAccountState.pushDeviceIds.1`), so the unpinned oracle answered differently on CI than on Go 1.27.
//!
//! `P2G_ORACLE_WRITE=1` rewrites the fixture from Go (after a Go change).

use std::path::{Path, PathBuf};
use std::process::Command;

const FIXTURE: &str = include_str!("p2g_local_oracle.json");

const ORACLE: &str = r#"package daemon

import (
	"encoding/base64"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

type p2gFile struct {
	Name  string ‵json:"name"‵
	Bytes string ‵json:"bytes"‵
}

type p2gRead struct {
	State       *string  ‵json:"state"‵
	Token       *string  ‵json:"token"‵
	Loaded      string   ‵json:"loaded"‵
	Entitlement string   ‵json:"entitlement"‵
	Logs        []string ‵json:"logs"‵
}

type p2gDelay struct {
	Claims   string ‵json:"claims"‵
	DelayNs  int64  ‵json:"delayNs"‵
	NeedsNow bool   ‵json:"needsNow"‵
}

type p2gClaims struct {
	Claims       string          ‵json:"claims"‵
	Iat          int64           ‵json:"iat"‵
	Exp          int64           ‵json:"exp"‵
	RelayAllowed bool            ‵json:"relayAllowed"‵
	HasRelayFlag bool            ‵json:"hasRelayFlag"‵
	OK           bool            ‵json:"ok"‵
	Allows       bool            ‵json:"allows"‵
	Refuses      bool            ‵json:"refuses"‵
	Early        json.RawMessage ‵json:"early"‵
}

type p2gOut struct {
	Files  []p2gFile   ‵json:"files"‵
	Reads  []p2gRead   ‵json:"reads"‵
	Delays []p2gDelay  ‵json:"delays"‵
	Claims []p2gClaims ‵json:"claims"‵
}

func p2gJWT(claims string) string {
	return "eyJhbGciOiJFZERTQSJ9." + base64.RawURLEncoding.EncodeToString([]byte(claims)) + ".sig"
}

func p2gStr(s string) *string { return &s }

func TestP2GLocalOracle(t *testing.T) {
	outPath := os.Getenv("P2G_ORACLE_OUT")
	if outPath == "" {
		t.Skip("P2G_ORACLE_OUT not set")
	}
	st, err := state.OpenDir(filepath.Join(t.TempDir(), "pen"))
	if err != nil {
		t.Fatal(err)
	}
	var logs []string
	d := &Daemon{st: st}
	d.opt.Logf = func(f string, a ...any) { logs = append(logs, fmt.Sprintf(f, a...)) }
	var out p2gOut
	read := func(name string) string {
		b, err := os.ReadFile(st.Path(name))
		if err != nil {
			t.Fatal(err)
		}
		return string(b)
	}
	states := []*LocalAccountState{
		{AccountID: "acct_1", LoginURL: "https://auth.example", Provider: "google",
			Identities: []login.AccountIdentity{
				{Provider: "google", ProviderSub: "g-1", Email: "a<b@example.com", DisplayName: "A", Verified: true, LinkedAt: 1700000000000},
				{Provider: "github", ProviderSub: "h-2"},
			},
			PushDeviceIDs: []string{"dev-1", "dev:2"}, EntitlementRaw: []byte("secret-jwt"), MeshVouched: true},
		{AccountID: "a", EntitlementRaw: []byte("secret-jwt")},
		{},
	}
	for i, s := range states {
		if err := d.persistLocalAccountState(s); err != nil {
			t.Fatal(err)
		}
		out.Files = append(out.Files, p2gFile{fmt.Sprintf("account_state.json#%d", i), read(accountStateFile)})
	}
	if err := d.persistEntitlementToken([]byte(" tok-1 \n")); err != nil {
		t.Fatal(err)
	}
	out.Files = append(out.Files, p2gFile{"entitlement.token", read(entitlementTokenFile)})
	for i, in := range []deleteIntent{
		{AccountID: "acct_1", LoginURL: "https://auth.example", StartedAtMs: 1700000000000},
		{RemoteDeleted: true},
	} {
		if err := d.saveDeleteIntent(in); err != nil {
			t.Fatal(err)
		}
		out.Files = append(out.Files, p2gFile{fmt.Sprintf("delete_intent.json#%d", i), read(deleteIntentFile)})
	}
	reads := []p2gRead{
		{State: p2gStr("{\"ACCOUNTID\":\"x\",\"accountId\":null,\"pushDeviceIds\":[\"a\",null],\"account_identities\":[{\"provider\":\"p\",\"PROVIDERSUB\":\"s\",\"linkedAt\":5},null],\"meshVouched\":true,\"extra\":{\"y\":1}}"), Token: p2gStr(" t1 \n")},
		{State: p2gStr("{\"accountId\":5,\"provider\":\"p\"}")},
		{State: p2gStr("{\"accountId\":5}"), Token: p2gStr("t2")},
		{State: p2gStr("[1]")},
		{State: p2gStr("{\"pushDeviceIds\":\"x\"}")},
		{Token: p2gStr("  \n")},
		{State: p2gStr("{\"account_identities\":[{\"verified\":\"yes\"}]}")},
		{State: p2gStr("{\"provider\":\"\u017fome\",\"loginurl\":\"u\",\"LoginUrl\":\"v\"}")},
		{State: p2gStr("null"), Token: p2gStr("t3")},
		{State: p2gStr("{\"pushDeviceIds\":[\"a\",5]}")},
		{State: p2gStr("{\"account_identities\":[{},5]}")},
		{State: p2gStr("{\"account_identities\":[{\"linkedAt\":1.5}]}")},
		{State: p2gStr("{\"meshVouched\":1,\"accountId\":\"late\"}")},
		{State: p2gStr("{\"account_identities\":{}}")},
	}
	for _, r := range reads {
		_ = os.Remove(st.Path(accountStateFile))
		_ = os.Remove(st.Path(entitlementTokenFile))
		if r.State != nil {
			if err := st.WriteAtomic(accountStateFile, []byte(*r.State), 0o600); err != nil {
				t.Fatal(err)
			}
		}
		if r.Token != nil {
			if err := st.WriteAtomic(entitlementTokenFile, []byte(*r.Token), 0o600); err != nil {
				t.Fatal(err)
			}
		}
		logs = []string{}
		d.localAcct = nil
		d.loadLocalAccountState()
		r.Loaded = "null"
		if d.localAcct != nil {
			b, _ := json.MarshalIndent(d.localAcct, "", "  ")
			r.Loaded = string(b)
			r.Entitlement = string(d.localAcct.EntitlementRaw)
		}
		r.Logs = logs
		out.Reads = append(out.Reads, r)
	}
	now := time.Unix(1000000, 0)
	for _, c := range []string{
		"{}",
		"{\"relayAllowed\":false,\"exp\":2000000}",
		"{\"relayAllowed\":true}",
		"{\"iat\":1000000,\"exp\":1001800}",
		"{\"iat\":1000000,\"exp\":1000360}",
		"{\"exp\":1000600}",
		"{\"iat\":999000,\"exp\":1000200}",
		"{\"exp\":999999,\"relayAllowed\":true}",
		"{\"iat\":2000000,\"exp\":1000400}",
		"{\"iat\":1000000,\"exp\":1000001}",
		"{\"exp\":-5,\"relayAllowed\":true}",
		"{\"exp\":\"x\"}",
		"[]",
	} {
		dl, needs := computeEntitlementRefreshDelay(now, p2gJWT(c), 5*time.Minute)
		out.Delays = append(out.Delays, p2gDelay{c, int64(dl), needs})
	}
	dl, needs := computeEntitlementRefreshDelay(now, "", 5*time.Minute)
	out.Delays = append(out.Delays, p2gDelay{"<empty token>", int64(dl), needs})
	for _, c := range []string{
		"{\"tier\":\"ultra\",\"relayAllowed\":true,\"capBytes\":0,\"allowProxy\":true}",
		"{\"tier\":\"pro\",\"relayAllowed\":true}",
		"{\"tier\":\"free\",\"relayAllowed\":true}",
		"{\"tier\":\"waitlist\",\"relayAllowed\":false}",
		"{\"tier\":\"waitlist\"}",
		"{\"tier\":\" PRO \",\"hostsUsed\":2,\"phonesUsed\":0,\"monthlyCapBytes\":7,\"capBytes\":9}",
		"{\"capBytes\":9}",
		"{\"relayAllowed\":false,\"tier\":\"pro\",\"status\":\"active\"}",
		"{\"tier\":\"pro\",\"status\":\" early_access \",\"maxHosts\":4}",
		"{\"tier\":\"team\",\"relayAllowed\":true,\"status\":\"custom\"}",
		"{\"exp\":5}",
		"{\"iat\":1,\"exp\":2,\"relayAllowed\":true}",
		"{\"iat\":1,\"exp\":2,\"relayAllowed\":null}",
		"{\"maxHosts\":1.5,\"tier\":\"pro\"}",
		"{\"Tier\":\"pro\",\"RELAYALLOWED\":true,\"EXP\":7}",
		"not json",
	} {
		tm := decodeEntitlementTiming(p2gJWT(c))
		early, _ := json.Marshal(decodeEntitlementEarlyAccess(p2gJWT(c)))
		out.Claims = append(out.Claims, p2gClaims{c, tm.iatSec, tm.expSec, tm.relayAllowed, tm.hasRelayFlag, tm.ok,
			entitlementAllowsRelay(p2gJWT(c)), EntitlementRefusesRelay(p2gJWT(c)), early})
	}
	b, err := json.MarshalIndent(out, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(outPath, append(b, '\n'), 0o600); err != nil {
		t.Fatal(err)
	}
}
"#;

fn pen_dir() -> PathBuf {
    // Plain on Windows: Go matches overlay keys against its own (plain) file names, so a verbatim `\\?\C:\...` key
    // never replaces anything, `go test` runs no test and writes no answer.
    let pen = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../pen")
        .canonicalize()
        .unwrap();
    goat2_engine_api::verbatim::plain_path(&pen).into_owned()
}

#[test]
fn go_writes_and_reads_the_fixture_bytes() {
    let work = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("p2g-local-oracle");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).unwrap();
    let pen = pen_dir();
    let virt = pen.join("internal/daemon/zz_p2g_local_oracle_test.go");
    assert!(!virt.exists(), "the overlay must not shadow a real file");
    let real = work.join("oracle_test.go");
    std::fs::write(&real, ORACLE.replace('\u{2035}', "\u{60}")).unwrap();
    let overlay = work.join("overlay.json");
    let map = serde_json::json!({"Replace": {virt.to_str().unwrap(): real.to_str().unwrap()}});
    std::fs::write(&overlay, serde_json::to_vec(&map).unwrap()).unwrap();
    let out = work.join("out.json");
    let home = tempfile::Builder::new()
        .prefix("p2g-home-")
        .tempdir()
        .unwrap();
    let cache = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("p2g-go-oracles/cache");
    let tmp = work.join("tmp");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::create_dir_all(&tmp).unwrap();
    let mut cmd = Command::new("go");
    cmd.env("HOME", home.path())
        .env("GOCACHE", &cache)
        .env("TMPDIR", &tmp)
        .env("GOTOOLCHAIN", "local")
        .env("P2G_ORACLE_OUT", &out);
    if let Some(gopath) = std::env::var_os("GOPATH") {
        cmd.env("GOPATH", gopath);
    } else if let Some(h) = std::env::var_os("HOME") {
        cmd.env("GOPATH", PathBuf::from(h).join("go"));
    }
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    // The engine the fixture and the Rust port follow, on Go 1.26 and Go 1.27 alike (see the module comment).
    cmd.env("GOEXPERIMENT", "jsonv2");
    let status = cmd
        .current_dir(&pen)
        .arg("test")
        .arg(format!("-overlay={}", overlay.display()))
        .args([
            "-run",
            "^TestP2GLocalOracle$",
            "-count=1",
            "./internal/daemon",
        ])
        .status()
        .expect("Go is required for the account oracle");
    assert!(status.success(), "the Go oracle failed");
    let got = std::fs::read_to_string(&out).unwrap();
    if std::env::var_os("P2G_ORACLE_WRITE").is_some() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/p2g_local_oracle.json");
        std::fs::write(fixture, &got).unwrap();
        return;
    }
    assert_eq!(
        got, FIXTURE,
        "Go's answer differs from tests/p2g_local_oracle.json"
    );
}
