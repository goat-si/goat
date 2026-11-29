package cli

import (
	"strings"
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/mesh"
)

func TestResolveAcceptsSshAliasNameNodeIDAndUniquePrefix(t *testing.T) {
	ms := []mesh.Member{
		{Name: "web", NodeID: "abcdefghijklmnopqrstuvwxyz"},
		{Name: "db", NodeID: "abcdzzzzzzzzzzzzzzzzzzzzzz"},
		{Name: "twin", NodeID: "qqqqaaaaaaaaaaaaaaaaaaaaaa"},
		{Name: "twin", NodeID: "qqqqbbbbbbbbbbbbbbbbbbbbbb"},
	}
	for arg, want := range map[string]string{
		"web": "web", "goat2-pen-db": "db", "abcdefghijklmnopqrstuvwxyz": "web", "abcde": "web", "goat2-pen-qqqqa": "twin",
	} {
		m, err := Resolve(ms, arg)
		if err != nil || m.Name != want {
			t.Fatalf("%s: got %q, %v", arg, m.Name, err)
		}
	}
	for arg, msg := range map[string]string{"abcd": "matches", "twin": "matches", "abc": "at least 4", "nope": "no node"} {
		if _, err := Resolve(ms, arg); err == nil || !strings.Contains(err.Error(), msg) {
			t.Fatalf("%s: got %v, want %q", arg, err, msg)
		}
	}
}

func TestAMemberWhoseNameStartsWithPenResolvesByNameAndAlias(t *testing.T) {
	ms := []mesh.Member{
		{Name: "goat2-pen-e2e-a", NodeID: "qms4f24hqqqqqqqqqqqqqqqqqq"},
		{Name: "a", NodeID: "aaaaaaaaaaaaaaaaaaaaaaaaaa"},
		{Name: "goat2-pen-a", NodeID: "bbbbbbbbbbbbbbbbbbbbbbbbbb"},
	}
	// ssh-config writes Host goat2-pen-<name>, so "goat2-pen-a" is the alias of "a" even when "goat2-pen-a" exists.
	for arg, want := range map[string]string{
		"goat2-pen-e2e-a": "goat2-pen-e2e-a", "goat2-pen-goat2-pen-e2e-a": "goat2-pen-e2e-a", "goat2-pen-a": "a", "goat2-pen-goat2-pen-a": "goat2-pen-a",
	} {
		m, err := Resolve(ms, arg)
		if err != nil || m.Name != want {
			t.Fatalf("%s: got %q, %v; want %q", arg, m.Name, err, want)
		}
	}
}
