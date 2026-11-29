#!/bin/sh
# Writes crates/goat2-mesh/src/pen/vectors/service-dev.json: one local delivery (line 1, line 2, line 3) as a
# GOAT 2 (Dev) Pen node computes it, with the node's own identityLine, serviceMAC and state.Proto() in a Dev
# build (pen/scripts/devsrc.sh copy, state.Channel=dev). pen/protocol/vectors/service.json covers release only.
#   crates/goat2-mesh/scripts/gen-dev-service-vector.sh
set -eu
repo="$(cd "$(dirname "$0")/../../.." && pwd)"
mkdir -p "$HOME/.cache/goat2/scratch/mesh"
src="$(mktemp -d "$HOME/.cache/goat2/scratch/mesh/devvec.XXXXXX")"
trap 'rm -rf "$src"' EXIT
"$repo/pen/scripts/devsrc.sh" "$src"
cat >"$src/internal/daemon/zz_devvector_test.go" <<'EOF'
package daemon

import (
	"bytes"
	"encoding/json"
	"os"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
	"github.com/goat-si/goat/apps/pen/internal/state"
)

func TestWriteDevServiceVector(t *testing.T) {
	if state.Channel != "dev" {
		t.Fatal("build with state.Channel=dev")
	}
	f := func(b byte) []byte { return bytes.Repeat([]byte{b}, 32) }
	key, nd, ng := f(0x11), f(0x22), f(0x33)
	caller := mesh.Member{NodeID: "bbbbbbbbbbbbbbbbbbbbbbbbbb", SignPub: strictB64.EncodeToString(f(0x44)),
		NoisePub: strictB64.EncodeToString(f(0x55)), Name: "caller-1"}
	meshID, self, name := "mmmmmmmmmmmmmmmmmmmmmmmmmm", "ssssssssssssssssssssssssss", "goat2"
	j, err := identityLine(meshID, self, caller, name)
	if err != nil {
		t.Fatal(err)
	}
	a := serviceMAC(key, state.Proto()+"-svc/1 "+name, nd, ng)
	b := serviceMAC(key, state.Proto()+"-svc/1 pen", nd, ng, j)
	out, _ := json.MarshalIndent(map[string]string{
		"note":  "crates/goat2-mesh/scripts/gen-dev-service-vector.sh (a Dev build of pen/: state.Proto() = " + state.Proto() + ")",
		"key":   strictB64.EncodeToString(key), "name": name,
		"nd":    strictB64.EncodeToString(nd), "ng": strictB64.EncodeToString(ng),
		"mesh":  meshID, "self": self,
		"line1": "PENSVC/1 " + strictB64.EncodeToString(nd) + "\n",
		"line2": strictB64.EncodeToString(ng) + " " + strictB64.EncodeToString(a) + "\n",
		"line3": string(j) + " " + strictB64.EncodeToString(b) + "\n",
	}, "", "  ")
	if err := os.WriteFile(os.Getenv("DEV_VECTOR_OUT"), append(out, '\n'), 0o644); err != nil {
		t.Fatal(err)
	}
}
EOF
cd "$src"
DEV_VECTOR_OUT="$repo/crates/goat2-mesh/src/pen/vectors/service-dev.json" "${GO:-go}" test ./internal/daemon -run '^TestWriteDevServiceVector$' -count=1 \
	-ldflags "-X github.com/goat-si/goat/apps/pen/internal/state.Channel=dev" >/dev/null
