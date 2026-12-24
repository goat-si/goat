// Command logintest runs the fake login service for scripts (loginnode.sh). It prints "url <URL>"
// once it listens and approves every device flow for the --approve account.
package main

import (
	"flag"
	"fmt"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/logintest"
)

func main() {
	listen := flag.String("listen", "127.0.0.1:0", "address to listen on")
	approve := flag.String("approve", "", "sub,email[,accountId] to approve every sign-in as")
	fleetReset := flag.Bool("fleet-reset", false, "offer fleet resets")
	recoveryCode := flag.String("recovery-code", "", "the code a fleet reset must carry")
	loseFirst := flag.Bool("lose-first-reset-answer", false, "act on the first fleet reset and answer 502")
	gate := flag.String("reset-gate", "", "folder: a valid fleet reset writes the file asked there and waits for the file go")
	flag.Parse()
	s := logintest.New()
	s.FleetReset, s.RecoveryCode = *fleetReset, *recoveryCode
	s.LoseFleetResetAnswer.Store(*loseFirst)
	s.OnFleetReset = func() {
		if s.FleetResets() > 0 {
			s.LoseFleetResetAnswer.Store(false)
		}
		if *gate == "" {
			return
		}
		os.WriteFile(filepath.Join(*gate, "asked"), nil, 0o600)
		for range 3000 {
			if _, err := os.Stat(filepath.Join(*gate, "go")); err == nil {
				return
			}
			time.Sleep(10 * time.Millisecond)
		}
	}
	if *approve != "" {
		acct, ok := logintest.SplitAccount(*approve)
		if !ok {
			fmt.Fprintln(os.Stderr, "logintest: --approve wants sub,email")
			os.Exit(2)
		}
		s.AutoApprove = &acct
	}
	ln, err := net.Listen("tcp", *listen)
	if err != nil {
		fmt.Fprintln(os.Stderr, "logintest:", err)
		os.Exit(1)
	}
	s.URL = "http://" + ln.Addr().String()
	fmt.Println("url", s.URL)
	fmt.Fprintln(os.Stderr, http.Serve(ln, s))
	os.Exit(1)
}
