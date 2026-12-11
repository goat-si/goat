package daemon

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/goat-si/goat/apps/pen/internal/ident"
	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
)

func TestVouchCapacityForgetAndEligibility(t *testing.T) {
	s := logintest.New()
	s.Start()
	defer s.Close()
	s.SetMaxHosts("acct", 2)
	newID := func() *ident.Identity {
		id, err := ident.Generate(nil)
		if err != nil {
			t.Fatal(err)
		}
		return id
	}
	leader, member, next := newID(), newID(), newID()
	s.RegisterNode("acct", "mesh", leader, "leader")
	c := login.New(s.URL)
	vouch := func(by, who *ident.Identity) (*login.VouchResult, error) {
		return c.Vouch(context.Background(), by, "acct", "mesh", who.SignPub, who.NoisePub, "host", time.Now())
	}
	res, err := vouch(leader, member)
	if err != nil || res.ActiveHosts != 2 {
		t.Fatalf("first vouch %+v: %v", res, err)
	}
	res, err = vouch(leader, member)
	if err != nil || !res.AlreadyRegistered || res.ActiveHosts != 2 {
		t.Fatalf("idempotent %+v: %v", res, err)
	}
	_, err = vouch(member, next)
	var denied *login.VouchError
	if !errors.As(err, &denied) || denied.Code != "voucher_not_eligible" {
		t.Fatalf("member voucher: %v", err)
	}
	_, err = vouch(leader, next)
	var full *login.DeviceLimitError
	if !errors.As(err, &full) || full.ActiveHosts != 2 || full.Limit != 2 {
		t.Fatalf("capacity: %v", err)
	}
	if err := c.Forget(context.Background(), leader, member.NodeID(), time.Now()); err != nil {
		t.Fatal(err)
	}
	res, err = vouch(leader, next)
	if err != nil || res.ActiveHosts != 2 {
		t.Fatalf("vouch after forget %+v: %v", res, err)
	}
}

func TestForgottenMemberHasFortyMinuteFence(t *testing.T) {
	s := logintest.New()
	s.Start()
	defer s.Close()
	clk := &clock{}
	clk.ms.Store(time.Now().UnixMilli())
	s.SetNow(clk.now)
	leader, _ := ident.Generate(nil)
	member, _ := ident.Generate(nil)
	s.RegisterNode("acct", "mesh", leader, "leader")
	c := login.New(s.URL)
	vouch := func() error {
		_, err := c.Vouch(context.Background(), leader, "acct", "mesh", member.SignPub, member.NoisePub, "host", clk.now())
		return err
	}
	if err := vouch(); err != nil {
		t.Fatal(err)
	}
	if err := c.Forget(context.Background(), leader, member.NodeID(), clk.now()); err != nil {
		t.Fatal(err)
	}
	clk.advance(time.Minute)
	var denied *login.VouchError
	if err := vouch(); !errors.As(err, &denied) || denied.Code != "member_forgotten" {
		t.Fatalf("want member_forgotten, got %v", err)
	}
	clk.advance(39 * time.Minute)
	if err := vouch(); err != nil {
		t.Fatalf("after fence: %v", err)
	}
}
