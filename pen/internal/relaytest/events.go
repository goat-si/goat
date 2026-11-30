package relaytest

import (
	"encoding/json"
	"io"
	"sort"
	"sync"
	"time"
)

// EventLog writes one JSON object per line for an outside harness (lane D's mesh-start parity harness): every line
// has "ts_ms", milliseconds since the log started on one monotonic clock, and "ev", its kind. Each line is written
// and flushed (one Write call) before Emit returns. It keeps totals for Summary.
type EventLog struct {
	mu     sync.Mutex
	w      io.Writer
	start  time.Time
	totals map[string]int64
	err    error
}

// NewEventLog starts a log on w with a {"ev":"start","wall_ms":...} line.
func NewEventLog(w io.Writer) *EventLog {
	l := &EventLog{w: w, start: time.Now(), totals: map[string]int64{}}
	l.Emit("start", "wall_ms", l.start.UnixMilli())
	return l
}

// Emit writes one event with the given key/value pairs.
func (l *EventLog) Emit(ev string, kv ...any) {
	if l == nil {
		return
	}
	m := make(map[string]any, len(kv)/2+2)
	for i := 0; i+1 < len(kv); i += 2 {
		m[kv[i].(string)] = kv[i+1]
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	m["ev"] = ev
	m["ts_ms"] = time.Since(l.start).Milliseconds()
	l.totals[ev]++
	l.write(m)
}

// Add adds n to a total Summary reports (bytes, records) without writing a line.
func (l *EventLog) Add(key string, n int64) {
	if l == nil {
		return
	}
	l.mu.Lock()
	l.totals[key] += n
	l.mu.Unlock()
}

// Totals returns a copy of the counts: one per event kind and every Add key.
func (l *EventLog) Totals() map[string]int64 {
	l.mu.Lock()
	defer l.mu.Unlock()
	out := make(map[string]int64, len(l.totals))
	for k, v := range l.totals {
		out[k] = v
	}
	return out
}

// Summary writes the final {"ev":"summary","totals":{...}} line.
func (l *EventLog) Summary() {
	if l == nil {
		return
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	keys := make([]string, 0, len(l.totals))
	for k := range l.totals {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	t := make(map[string]int64, len(keys))
	for _, k := range keys {
		t[k] = l.totals[k]
	}
	l.write(map[string]any{"ev": "summary", "ts_ms": time.Since(l.start).Milliseconds(), "totals": t})
}

// Err is the first write error, if any.
func (l *EventLog) Err() error {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.err
}

func (l *EventLog) write(m map[string]any) {
	b, err := json.Marshal(m)
	if err == nil {
		_, err = l.w.Write(append(b, '\n'))
	}
	if err != nil && l.err == nil {
		l.err = err
	}
}
