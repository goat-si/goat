package mobile

import (
	"testing"

	"github.com/goat-si/goat/apps/pen/internal/login"
	"github.com/goat-si/goat/apps/pen/internal/logintest"
)

func TestSignInWithAppleUsesVerifiedMobileAccount(t *testing.T) {
	service := logintest.New()
	service.Start()
	t.Cleanup(service.Close)
	service.RegisterAppleToken("fixture", login.Account{
		AccountID: "acct_fixture", Sub: "apple_subject", Provider: login.ProviderApple,
	})
	phone, err := NewIdentity()
	if err != nil {
		t.Fatal("could not generate phone identity")
	}
	result, err := SignInWithApple(phone, service.URL, "iPhone", "fixture", "", "nonce", 5000)
	if err != nil || result == nil || result.Pending || result.Provider != login.ProviderApple ||
		result.AccountID != "acct_fixture" || result.AssertionJSON == "" {
		t.Fatal("Apple exchange did not return a verified mobile account")
	}
	if _, err := SignInWithApple(phone, service.URL, "iPhone", "unknown", "", "nonce", 5000); err == nil {
		t.Fatal("Apple exchange accepted an unrecognized credential")
	}
}
