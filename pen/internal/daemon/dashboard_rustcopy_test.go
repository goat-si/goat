package daemon

import (
	"bytes"
	"os"
	"path/filepath"
	"testing"
)

// goat2-pen-node has a copy of the dashboard's files, so that pen/ can go. Until it does, both daemons serve one page.
func TestTheRustDashboardFilesAreTheSame(t *testing.T) {
	for _, name := range []string{"index.html", "app.js", "style.css"} {
		here, err := os.ReadFile(filepath.Join("dashboard", name))
		if err != nil {
			t.Fatal(err)
		}
		rust, err := os.ReadFile(filepath.Join("..", "..", "..", "crates", "goat2-pen-node", "src", "dashboard", "assets", name))
		if err != nil {
			t.Fatal(err)
		}
		if !bytes.Equal(here, rust) {
			t.Fatalf("%s differs from crates/goat2-pen-node/src/dashboard/assets/%s; change both", name, name)
		}
	}
}
