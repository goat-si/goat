// Package state owns the node's directory: identity, config and the writer lock.
package state

import (
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/ident"
)

// Store is one state directory.
type Store struct{ Dir string }

// Dir is $GOAT2_PEN_HOME or ~/.goat2/pen ($GOAT2_DEV_PEN_HOME or ~/.goat2-dev/pen in a Dev build, names.go).
func Dir() (string, error) {
	if d := os.Getenv(HomeEnv()); d != "" {
		return filepath.Abs(d)
	}
	h, err := os.UserHomeDir()
	if err != nil {
		return "", err
	}
	return filepath.Join(append([]string{h}, HomeDirParts()...)...), nil
}

// Open opens (and creates, private to this user) the state directory.
func Open() (*Store, error) {
	d, err := Dir()
	if err != nil {
		return nil, err
	}
	return OpenDir(d)
}

// OpenDir opens a specific directory and makes it private to this user: mode 0700, or on Windows a
// protected DACL with one ACE for this user that its files inherit.
func OpenDir(d string) (*Store, error) {
	// Before anything is created or changed there: the other channel's default folder, however it is
	// spelled or reached, stays untouched (review of 6c2bf57aa10, finding 2).
	if isOtherChannelsDefault(d) {
		return nil, fmt.Errorf("%s is the other Pen 2 channel's default folder; this %s never uses it", d, Binary())
	}
	if err := os.MkdirAll(d, 0o700); err != nil {
		return nil, err
	}
	if err := restrictDir(d); err != nil {
		return nil, err
	}
	s := &Store{Dir: d}
	if err := s.claimChannel(); err != nil {
		return nil, err
	}
	return s, nil
}

// channelFile marks which Pen 2 node a state folder belongs to (release or dev). GOAT 2 addition (review of
// e3ba01cca05, finding 3): a goat2-dev-pen never reads, starts or stops the release node's folder, even when
// pointed at it by hand, and the other way round.
const channelFile = "channel"

func (s *Store) claimChannel() error {
	want := channelName()
	b, err := os.ReadFile(s.Path(channelFile))
	switch {
	case err == nil:
		if got := strings.TrimSpace(string(b)); got != want {
			return fmt.Errorf("%s belongs to the %s Pen 2 node; this %s is the %s one", s.Dir, got, Binary(), want)
		}
		return nil
	case errors.Is(err, os.ErrNotExist):
		// A folder that already holds a node but no channel record was made before records existed. Only
		// this build's own default folder is claimed then; any other such folder could be the other
		// channel's node, so it is refused until a person marks it (review of 3f9bd5a6305, finding 1).
		if _, ierr := os.Stat(s.Path("identity.json")); ierr == nil && !samePath(s.Dir, defaultDir(HomeDirParts())) {
			return fmt.Errorf("%s holds a Pen 2 node but no channel record; if it is this %s's node, run: echo %s > %s",
				s.Dir, Binary(), want, s.Path(channelFile))
		}
		return s.claimOnce(want)
	default:
		return err
	}
}

// claimOnce writes the channel record only if no one wrote one meanwhile: the record is written whole to a
// temporary file and hard-linked into place, which fails if the name exists, so of two builds claiming
// one new folder at once exactly one wins and the other reads the winner's whole record (review of
// 82498b729b2, finding 2).
func (s *Store) claimOnce(want string) error {
	f, err := os.CreateTemp(s.Dir, "."+channelFile+".tmp*")
	if err != nil {
		return err
	}
	tmp := f.Name()
	defer os.Remove(tmp)
	_, werr := f.WriteString(want + "\n")
	if cerr := f.Close(); werr == nil {
		werr = cerr
	}
	if werr != nil {
		return werr
	}
	if err := os.Link(tmp, s.Path(channelFile)); err != nil && !errors.Is(err, os.ErrExist) {
		return err
	}
	b, err := os.ReadFile(s.Path(channelFile))
	if err != nil {
		return err
	}
	if got := strings.TrimSpace(string(b)); got != want {
		return fmt.Errorf("%s belongs to the %s Pen 2 node; this %s is the %s one", s.Dir, got, Binary(), want)
	}
	return nil
}

// defaultDir is home joined with parts ("" when there is no home).
func defaultDir(parts []string) string {
	h, err := os.UserHomeDir()
	if err != nil {
		return ""
	}
	return filepath.Join(append([]string{h}, parts...)...)
}

// isOtherChannelsDefault: ~/.goat2-dev/pen for a release build, ~/.goat2/pen for a Dev build.
func isOtherChannelsDefault(d string) bool {
	other := ".goat2-dev"
	if Channel == "dev" {
		other = ".goat2"
	}
	return samePath(d, defaultDir([]string{other, "pen"}))
}

// samePath compares two folders as the file system sees them: symlinks resolved through the longest
// part that exists, and without regard to case where the default file systems ignore it (macOS, Windows).
func samePath(a, b string) bool {
	if a == "" || b == "" {
		return false
	}
	ca, cb := resolved(a), resolved(b)
	if runtime.GOOS == "darwin" || runtime.GOOS == "windows" {
		return strings.EqualFold(ca, cb)
	}
	return ca == cb
}

func resolved(p string) string {
	abs, err := filepath.Abs(p)
	if err != nil {
		return filepath.Clean(p)
	}
	rest := ""
	for cur := abs; ; {
		if r, err := filepath.EvalSymlinks(cur); err == nil {
			return filepath.Join(r, rest)
		}
		parent := filepath.Dir(cur)
		if parent == cur {
			return abs
		}
		rest = filepath.Join(filepath.Base(cur), rest)
		cur = parent
	}
}

// Path joins a file name to the directory.
func (s *Store) Path(name string) string { return filepath.Join(s.Dir, name) }

// WriteAtomic writes via a temp file and rename.
func (s *Store) WriteAtomic(name string, data []byte, perm os.FileMode) error {
	f, err := os.CreateTemp(s.Dir, "."+name+".tmp*")
	if err != nil {
		return err
	}
	tmp := f.Name()
	ok := false
	defer func() {
		if !ok {
			_ = os.Remove(tmp)
		}
	}()
	if err := f.Chmod(perm); err != nil {
		f.Close()
		return err
	}
	if _, err := f.Write(data); err != nil {
		f.Close()
		return err
	}
	if err := f.Sync(); err != nil {
		f.Close()
		return err
	}
	if err := f.Close(); err != nil {
		return err
	}
	if err := Replace(tmp, s.Path(name)); err != nil {
		return err
	}
	ok = true
	return nil
}

// WriteJSON writes v as indented JSON atomically.
func (s *Store) WriteJSON(name string, v any, perm os.FileMode) error {
	b, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		return err
	}
	return s.WriteAtomic(name, append(b, '\n'), perm)
}

// ReadBytes reads raw bytes from name; it reports false when the file does not exist. It takes no
// lock, so a reader never waits on another; on Windows it retries transient replace races.
func (s *Store) ReadBytes(name string) ([]byte, bool, error) {
	b, err := readFile(s.Path(name))
	if errors.Is(err, os.ErrNotExist) {
		return nil, false, nil
	}
	if err != nil {
		return nil, false, err
	}
	return b, true, nil
}

// ReadJSON reads name into v; it reports false when the file does not exist. It takes no lock, so a
// reader never waits on another; on Windows it retries the moment a concurrent replace refuses the open.
func (s *Store) ReadJSON(name string, v any) (bool, error) {
	b, err := readFile(s.Path(name))
	if errors.Is(err, os.ErrNotExist) {
		return false, nil
	}
	if err != nil {
		return false, err
	}
	if err := json.Unmarshal(b, v); err != nil {
		return false, fmt.Errorf("state: %s: %w", name, err)
	}
	return true, nil
}

// ErrLocked means another process holds the lock.
var ErrLocked = errors.New("state: locked by another process")

// Lock takes the exclusive writer lock on state.lock, waiting for it, and returns its release.
func (s *Store) Lock() (func(), error) {
	return lockPath(s.Path("state.lock"), true)
}

// TryLock takes an exclusive lock on path without waiting (ErrLocked when another process holds it).
// The lock lasts until the release or the process ends.
func TryLock(path string) (func(), error) { return lockPath(path, false) }

// WaitLock takes an exclusive lock on path, waiting for it, and returns its release.
func WaitLock(path string) (func(), error) { return lockPath(path, true) }

func lockPath(path string, wait bool) (func(), error) {
	f, err := os.OpenFile(path, os.O_CREATE|os.O_RDWR, 0o600)
	if err != nil {
		return nil, err
	}
	if err := lockFile(f, wait); err != nil {
		f.Close()
		return nil, err
	}
	return func() {
		unlockFile(f)
		f.Close()
	}, nil
}

type identityFile struct {
	SignSeed  string `json:"signSeed"`
	NoisePriv string `json:"noisePriv"`
}

// LoadIdentity reads identity.json; os.ErrNotExist when there is none.
func (s *Store) LoadIdentity() (*ident.Identity, error) {
	var f identityFile
	ok, err := s.ReadJSON("identity.json", &f)
	if err != nil {
		return nil, err
	}
	if !ok {
		return nil, os.ErrNotExist
	}
	seed, err1 := ident.B64.DecodeString(f.SignSeed)
	np, err2 := ident.B64.DecodeString(f.NoisePriv)
	if err1 != nil || err2 != nil {
		return nil, errors.New("state: identity.json is corrupt")
	}
	return ident.FromSeeds(seed, np)
}

// EnsureIdentity loads the identity or creates one. created reports a new identity.
func (s *Store) EnsureIdentity() (id *ident.Identity, created bool, err error) {
	return s.EnsureIdentityClearing("")
}

// EnsureIdentityClearing is EnsureIdentity that first removes the file marker (unless ""), in the same
// hold of the state lock: goat2-pen up, goat2-pen join and goat2-pen login start a node again by clearing the left marker
// and making its identity in one step, so a goat2-pen leave that deletes a node's files only while the
// marker is present (FinishLeave, under the same lock) cannot delete the new node's.
func (s *Store) EnsureIdentityClearing(marker string) (id *ident.Identity, created bool, err error) {
	unlock, err := s.Lock()
	if err != nil {
		return nil, false, err
	}
	defer unlock()
	if marker != "" {
		if err := os.Remove(s.Path(marker)); err != nil && !errors.Is(err, os.ErrNotExist) {
			return nil, false, err
		}
	}
	return s.ensureIdentityLocked()
}

// ErrMarked is EnsureIdentityUnless's refusal: the marker is present.
var ErrMarked = errors.New("state: marker present")

// EnsureIdentityUnless is EnsureIdentity that refuses (ErrMarked) while marker exists, in the same hold of the
// state lock: goat2-pen identity makes a node's keys without starting it, so it must neither clear a goat2-pen leave's marker
// nor make keys that the resumed leave would delete.
func (s *Store) EnsureIdentityUnless(marker string) (id *ident.Identity, created bool, err error) {
	unlock, err := s.Lock()
	if err != nil {
		return nil, false, err
	}
	defer unlock()
	if _, err := os.Stat(s.Path(marker)); err == nil {
		return nil, false, ErrMarked
	} else if !errors.Is(err, os.ErrNotExist) {
		return nil, false, err
	}
	return s.ensureIdentityLocked()
}

func (s *Store) ensureIdentityLocked() (id *ident.Identity, created bool, err error) {
	id, err = s.LoadIdentity()
	if err == nil {
		return id, false, nil
	}
	if !errors.Is(err, os.ErrNotExist) {
		return nil, false, err
	}
	id, err = ident.Generate(nil)
	if err != nil {
		return nil, false, err
	}
	f := identityFile{SignSeed: ident.B64.EncodeToString(id.SignPriv.Seed()), NoisePriv: ident.B64.EncodeToString(id.NoisePriv)}
	if err := s.WriteJSON("identity.json", f, 0o600); err != nil {
		return nil, false, err
	}
	return id, true, nil
}

// Config is config.json. Relays is the relay list; Relay repeats the first one so binaries that
// know only one relay still start.
type Config struct {
	Relay  string   `json:"relay"`
	Relays []string `json:"relays,omitempty"`
	// RelaysOff records that a person removed every relay on purpose (goat2-pen relay rm of the last one, op relays
	// with an empty list): a start with goat2-pen up --default-relays keeps such a node without relays. Setting any
	// relay clears it.
	RelaysOff bool   `json:"relaysOff,omitempty"`
	Name      string `json:"name"`
	// DownloadRelay serves install.sh and the binaries (install.sh sets it); invites name it.
	DownloadRelay string `json:"downloadRelay,omitempty"`
}

// RelayList is the node's relays; a v1 config's single relay migrates to a one-element list.
func (c Config) RelayList() []string {
	if len(c.Relays) == 0 && c.Relay != "" {
		return []string{c.Relay}
	}
	return c.Relays
}

// SetRelays replaces the relay list. A non-empty list clears RelaysOff.
func (c *Config) SetRelays(relays []string) {
	c.Relays = append([]string(nil), relays...)
	c.Relay = ""
	if len(relays) > 0 {
		c.Relay = relays[0]
		c.RelaysOff = false
	}
}

// LoadConfigFound reads config.json and reports whether the file existed.
func (s *Store) LoadConfigFound() (Config, bool, error) {
	var c Config
	found, err := s.ReadJSON("config.json", &c)
	return c, found, err
}

// LoadConfig reads config.json (zero value when absent).
func (s *Store) LoadConfig() (Config, error) {
	c, _, err := s.LoadConfigFound()
	return c, err
}

// SaveConfig writes config.json with both relays and relay (the first one, for older binaries).
func (s *Store) SaveConfig(c Config) error {
	c.SetRelays(c.RelayList())
	return s.WriteJSON("config.json", c, 0o600)
}

// UpdateConfig changes config.json read to write under the state lock, so a writer in another
// process (the daemon, goat2-pen relay download) never replaces a field it did not change with an older
// value.
func (s *Store) UpdateConfig(f func(*Config)) error {
	unlock, err := s.Lock()
	if err != nil {
		return err
	}
	defer unlock()
	c, err := s.LoadConfig()
	if err != nil {
		return err
	}
	f(&c)
	return s.SaveConfig(c)
}
