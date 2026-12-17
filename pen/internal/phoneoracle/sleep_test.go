package phoneoracle

import (
	"bytes"
	"crypto/ecdh"
	"crypto/rand"
	"errors"
	"testing"
)

func TestSleepEnvelopesOpenOnlyForTheirRecipientAndSigner(t *testing.T) {
	recip, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	other, err := ecdh.P256().GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	sender := seedIdentity(5)
	unsigned, err := SealSleepEnvelope(recip.PublicKey().Bytes(), []byte("wake"))
	if err != nil {
		t.Fatal(err)
	}
	signed, err := SealSleepEnvelopeSigned(recip.PublicKey().Bytes(), sender, []byte("wake"))
	if err != nil {
		t.Fatal(err)
	}
	for name, c := range map[string]struct {
		env     []byte
		version byte
		size    int
	}{"v1": {unsigned, SleepEnvelopeVersion, SleepEnvelopeOverhead + 4}, "v2": {signed, SleepEnvelopeVersionSigned, SleepSignedOverhead + 4}} {
		if len(c.env) != c.size {
			t.Fatalf("%s: %d bytes, want %d", name, len(c.env), c.size)
		}
		e, err := ParseSleepEnvelope(c.env, 4)
		if err != nil || e.Version != c.version {
			t.Fatalf("%s: parse %v (version %d)", name, err, e.Version)
		}
		if pt, err := e.Open(recip, 4); err != nil || string(pt) != "wake" {
			t.Fatalf("%s: open %q %v", name, pt, err)
		}
		if _, err := e.Open(other, 4); !errors.Is(err, ErrSleepEnvelopeInvalid) {
			t.Fatalf("%s: another recipient opened it: %v", name, err)
		}
		if _, err := ParseSleepEnvelope(c.env, 3); !errors.Is(err, ErrSleepEnvelopeInvalid) {
			t.Fatalf("%s: a payload over the cap parsed: %v", name, err)
		}
		tampered := bytes.Clone(c.env)
		tampered[len(tampered)-1] ^= 1
		if e, err := ParseSleepEnvelope(tampered, 4); err != nil {
			t.Fatal(err)
		} else if _, err := e.Open(recip, 4); !errors.Is(err, ErrSleepEnvelopeInvalid) {
			t.Fatalf("%s: a tampered envelope opened: %v", name, err)
		}
	}
	e, _ := ParseSleepEnvelope(signed, 4)
	if !bytes.Equal(e.SenderPub, sender.SignPub) || !e.VerifySender(recip.PublicKey().Bytes()) {
		t.Fatal("the signed envelope does not verify for its recipient")
	}
	if e.VerifySender(other.PublicKey().Bytes()) {
		t.Fatal("the signature verified for another recipient")
	}
	if e, _ := ParseSleepEnvelope(unsigned, 4); e.VerifySender(recip.PublicKey().Bytes()) {
		t.Fatal("an unsigned envelope verified a sender")
	}
	if _, err := ParseSleepEnvelope([]byte{3, 0}, 4); !errors.Is(err, ErrSleepEnvelopeInvalid) {
		t.Fatalf("an unknown version parsed: %v", err)
	}
}
