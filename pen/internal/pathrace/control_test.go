package pathrace

import (
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/session"
)

func TestControlServicesAndControlStream(t *testing.T) {
	if !ControlServices["goat2"] || !ControlServices["goat2-raft"] {
		t.Fatalf("ControlServices = %v, want goat2 and goat2-raft", ControlServices)
	}
	if ControlServices["goat2.raft"] {
		t.Fatalf("ControlServices must not include typo goat2.raft: %v", ControlServices)
	}

	cases := []struct {
		name    string
		payload session.Payload
		want    bool
	}{
		{"service goat2", session.Payload{V: 1, Stream: "service", Name: "goat2"}, true},
		{"service goat2-raft", session.Payload{V: 1, Stream: "service", Name: "goat2-raft"}, true},
		{"service goat2.raft typo", session.Payload{V: 1, Stream: "service", Name: "goat2.raft"}, false},
		{"service goat2-data", session.Payload{V: 1, Stream: "service", Name: "goat2-data"}, false},
		{"tcp stream", session.Payload{V: 1, Stream: "tcp", Port: 22}, false},
		{"service named tcp", session.Payload{V: 1, Stream: "service", Name: "tcp"}, false},
		{"mesh", session.Payload{V: 1, Stream: "mesh"}, true},
		{"join", session.Payload{V: 1, Stream: "join"}, true},
		{"account", session.Payload{V: 1, Stream: "account"}, true},
		{"service-pair", session.Payload{V: 1, Stream: "service-pair"}, true},
	}
	for _, tc := range cases {
		if got := ControlStream(tc.payload); got != tc.want {
			t.Errorf("%s: ControlStream(%+v) = %v, want %v", tc.name, tc.payload, got, tc.want)
		}
	}
}
