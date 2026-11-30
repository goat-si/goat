// Command relaytest serves the in-process relay stand-in on a local port for scripted checks.
// With -public it also serves a directory (install.sh, dl/) as the relay's static assets do.
//
// Relay test mode (GOAT 2 PART4 R-A, lane D's mesh-start harness): -members N starts N fake devices, members of one
// signed mesh with their own keys and uplinks, which only answer (mesh sync; service streams, piped by -service-map).
// -home-out DIR writes the state folder of a node under test admitted in that mesh (goat2-pen --home DIR, or
// GOAT2_PEN_HOME=DIR, starts it as a member), and -events FILE writes one JSON line per relay and fake-member event
// with a monotonic ts_ms, {"ev":"members_ready","n":N} once every fake member's uplink is up, and
// {"ev":"summary","totals":{...}} on SIGINT, SIGTERM or SIGHUP.
package main

import (
	"context"
	"flag"
	"fmt"
	"net"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"syscall"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/relayserver"
	"github.com/goat-si/goat/apps/pen/internal/relaytest"
)

func main() {
	addr := flag.String("addr", "127.0.0.1:0", "listen address")
	public := flag.String("public", "", "directory to serve for paths outside /v1/ and /healthz")
	forwardDelay := flag.Duration("forward-delay", 0, "hold each client message this long before forwarding it to the node")
	pongDelay := flag.Duration("pong-delay", 0, "answer client pings this much later")
	members := flag.Int("members", 0, fmt.Sprintf("start this many fake members (1 to %d) of one mesh", relaytest.MaxFleet))
	homeOut := flag.String("home-out", "", "with -members: write the node under test's state folder here")
	name := flag.String("name", "observed", "with -home-out: the node under test's name")
	events := flag.String("events", "", "write the JSON-lines event log to this file")
	serviceMap := flag.String("service-map", "", "with -members: file of \"<nodeId|#i|*> <host:port or /unix/path>\" lines (#i: the i-th fake member, see -members-out); fake members pipe accepted service streams there")
	membersOut := flag.String("members-out", "", "with -members: write \"<i> <nodeId>\" per fake member to this file before members_ready")
	flag.Parse()
	if (*homeOut != "" || *serviceMap != "" || *membersOut != "") && *members == 0 {
		fail(fmt.Errorf("-home-out, -service-map and -members-out need -members"))
	}
	ln, err := net.Listen("tcp", *addr)
	if err != nil {
		fail(err)
	}
	s := relaytest.NewUnstarted()
	s.ForwardDelay, s.PongDelay = *forwardDelay, *pongDelay
	if *members > 0 {
		// Every fake member's uplink and every session the node under test opens come from this machine: the
		// per-address cap is the relay's whole cap, so no socket is refused (429) for its address.
		s.Relay.MaxPerIP = relayserver.DefaultMaxSockets
	}
	var log *relaytest.EventLog
	var logFile *os.File
	if *events != "" {
		if logFile, err = os.Create(*events); err != nil {
			fail(err)
		}
		log = relaytest.NewEventLog(logFile)
		s.Log = log
	}
	var h http.Handler = s.Handler()
	if *public != "" {
		files := http.FileServer(http.Dir(*public))
		relay := h
		h = http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if strings.HasPrefix(r.URL.Path, "/v1/") || r.URL.Path == "/healthz" {
				relay.ServeHTTP(w, r)
				return
			}
			files.ServeHTTP(w, r)
		})
	}
	url := "http://" + ln.Addr().String()
	srv := &http.Server{Handler: h}
	go srv.Serve(ln)

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM, syscall.SIGHUP)
	defer stop()
	var fleet *relaytest.Fleet
	// shutdown stops the relay and the fleet and ends the log with its summary, after every socket's last event.
	shutdown := func() {
		stop()
		sctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		srv.Shutdown(sctx)
		cancel()
		s.Close()
		s.WaitSocketsDone(5 * time.Second)
		if fleet != nil {
			fleet.Close()
		}
		log.Summary()
		if logFile != nil {
			logFile.Close()
		}
	}
	// abort ends a start that failed, or that a signal ended, with an "aborted" line and the summary.
	abort := func(err error) {
		log.Emit("aborted", "reason", err.Error())
		shutdown()
		fail(err)
	}
	if *members > 0 {
		opt := relaytest.FleetOptions{Home: *homeOut, Name: *name, Log: log}
		if *serviceMap != "" {
			if opt.ServiceMap, err = relaytest.ReadServiceMap(*serviceMap); err != nil {
				abort(err)
			}
		}
		if fleet, err = relaytest.StartFleet(ctx, url, *members, opt); err != nil {
			abort(err)
		}
		if *membersOut != "" {
			if err := fleet.WriteMembers(*membersOut); err != nil {
				abort(err)
			}
		}
		rctx, cancel := context.WithTimeout(ctx, 2*time.Minute)
		err = fleet.WaitReady(rctx, s)
		cancel()
		if err != nil {
			abort(fmt.Errorf("fake members did not come up: %w", err))
		}
	}
	fmt.Printf("url %s\n", url)
	if fleet != nil {
		fmt.Printf("mesh %s observed %s members %d\n", fleet.MeshID, fleet.Observed.NodeID(), len(fleet.Members))
	}
	<-ctx.Done()
	shutdown()
}

func fail(err error) {
	fmt.Fprintln(os.Stderr, err)
	os.Exit(1)
}
