package login_test

import (
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Issue #6233: the login service has no page or call that resets an account's machines or fleet (`<login URL>/reset`
// answers 404 and `/device` only takes a user code), so no message, command output or dashboard text may send a
// person there. The service's own fleet reset call (issue #7089, fleetResetPath) is not such a page: it is a request
// this program makes, never a link for a person.
func TestNoMessagePointsAtAnAccountResetPageTheLoginServiceDoesNotHave(t *testing.T) {
	dead := []string{"/reset", "machine list at", "machine list on the sign-in page", "/device (after"}
	root := filepath.Join("..", "..")
	const fleetResetPath = "/v1/account/fleet/reset"
	checked := 0
	err := filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() {
			return nil
		}
		name := d.Name()
		if strings.HasSuffix(name, "_test.go") || !(strings.HasSuffix(name, ".go") || strings.HasSuffix(name, ".js") || strings.HasSuffix(name, ".html")) {
			return nil
		}
		src, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		checked++
		for _, s := range dead {
			if strings.Contains(strings.ReplaceAll(string(src), fleetResetPath, ""), s) {
				t.Errorf("%s still says %q", path, s)
			}
		}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	if checked < 50 {
		t.Fatalf("checked only %d files under %s", checked, root)
	}
}
