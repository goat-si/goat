package relays

import (
	"os"
	"path/filepath"
	"slices"
	"testing"
)

// goat2-pen-proto has these lists of its own, so that pen/ can go. Until it does, a relay added to one side only would
// make Go and Rust nodes of one channel disagree on what a phone may dial.
func TestTheRustListsNameTheSameRelays(t *testing.T) {
	for name, here := range map[string]string{"release.txt": release, "dev.txt": dev} {
		b, err := os.ReadFile(filepath.Join("..", "..", "..", "crates", "goat2-pen-proto", "src", "pen", "relays", name))
		if err != nil {
			t.Fatal(err)
		}
		if rust := Parse(string(b)); !slices.Equal(Parse(here), rust) {
			t.Fatalf("%s: Go lists %q, goat2-pen-proto %q", name, Parse(here), rust)
		}
	}
}
