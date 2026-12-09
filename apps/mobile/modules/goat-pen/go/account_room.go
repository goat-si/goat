package penbridge

import (
	"errors"
	"sync"

	"github.com/goat-si/goat/apps/pen/mobile"
)

// AccountRoomListener receives encrypted account-room presence updates, state changes, and errors.
// Every parameter type is gomobile-compatible.
type AccountRoomListener interface {
	OnPresence(snapshotJSON string)
	OnState(state string)
	OnError(message string)
}

type accountRoomListenerAdapter struct {
	listener AccountRoomListener
}

func (a accountRoomListenerAdapter) OnPresence(snapshotJSON string) {
	if a.listener != nil {
		a.listener.OnPresence(snapshotJSON)
	}
}

func (a accountRoomListenerAdapter) OnState(state string) {
	if a.listener != nil {
		a.listener.OnState(state)
	}
}

func (a accountRoomListenerAdapter) OnError(message string) {
	if a.listener != nil {
		a.listener.OnError(message)
	}
}

// AccountRoom wraps a mobile.AccountRoomSub for Swift and Kotlin handle management.
type AccountRoom struct {
	mu      sync.Mutex
	sub     *mobile.AccountRoomSub
	stopped bool
}

// Channel returns the compiled Pen channel ("dev" or "release").
func Channel() string {
	if mobile.Channel() == "dev" {
		return "dev"
	}
	return "release"
}

// SubscribeAccountRoom connects to relayURL's encrypted account-room stream for accountID using roomKey (32 bytes)
// and an optional Ed25519 JWT entitlement token.
func SubscribeAccountRoom(id *mobile.Identity, accountID string, roomKey []byte, relayURL, entitlement string, listener AccountRoomListener) (*AccountRoom, error) {
	if id == nil {
		return nil, errors.New("penbridge: identity is required")
	}
	var mListener mobile.AccountRoomListener
	if listener != nil {
		mListener = accountRoomListenerAdapter{listener: listener}
	}
	sub, err := mobile.SubscribeAccountRoomWithEntitlement(id, accountID, roomKey, relayURL, entitlement, mListener)
	if err != nil {
		return nil, err
	}
	return &AccountRoom{sub: sub}, nil
}

// SubscribeChannelAccountRoom derives a channel- and epoch-isolated 32-byte key from baseRoomKey
// and subscribes to relayURL's encrypted account-room stream.
func SubscribeChannelAccountRoom(id *mobile.Identity, accountID string, baseRoomKey []byte, epoch int64, relayURL, entitlement string, listener AccountRoomListener) (*AccountRoom, error) {
	if id == nil {
		return nil, errors.New("penbridge: identity is required")
	}
	var mListener mobile.AccountRoomListener
	if listener != nil {
		mListener = accountRoomListenerAdapter{listener: listener}
	}
	sub, err := mobile.SubscribeChannelAccountRoom(id, accountID, baseRoomKey, epoch, relayURL, entitlement, mListener)
	if err != nil {
		return nil, err
	}
	return &AccountRoom{sub: sub}, nil
}

// PublishPresence encrypts and publishes a presence delta for nodeID over the active account-room socket.
func (r *AccountRoom) PublishPresence(nodeID, name string, online bool, relay string) error {
	return r.PublishPresenceWithMeta(nodeID, name, online, relay, "")
}

// PublishPresenceWithMeta encrypts and publishes a presence delta with bounded JSON metadata.
func (r *AccountRoom) PublishPresenceWithMeta(nodeID, name string, online bool, relay, metaJSON string) error {
	r.mu.Lock()
	sub := r.sub
	stopped := r.stopped
	r.mu.Unlock()
	if stopped || sub == nil {
		return errors.New("penbridge: account room stopped")
	}
	return sub.PublishPresenceWithMeta(nodeID, name, online, relay, metaJSON)
}

// UpdateNetworkState informs the account room of connectivity/lifecycle transitions:
// "wifi", "cellular", "offline", "background", or "foreground".
func (r *AccountRoom) UpdateNetworkState(state string) error {
	r.mu.Lock()
	sub := r.sub
	stopped := r.stopped
	r.mu.Unlock()
	if stopped || sub == nil {
		return errors.New("penbridge: account room stopped")
	}
	return sub.UpdateNetworkState(state)
}

// SnapshotJSON returns the latest decrypted presence snapshot JSON (empty object if stopped).
func (r *AccountRoom) SnapshotJSON() string {
	r.mu.Lock()
	sub := r.sub
	stopped := r.stopped
	r.mu.Unlock()
	if stopped || sub == nil {
		return "{}"
	}
	return sub.SnapshotJSON()
}

// NetworkState returns the current network/lifecycle state string.
func (r *AccountRoom) NetworkState() string {
	r.mu.Lock()
	sub := r.sub
	stopped := r.stopped
	r.mu.Unlock()
	if stopped || sub == nil {
		return mobile.NetworkStateOffline
	}
	return sub.NetworkState()
}

// Stop closes the account-room subscription, cancels background goroutines, and zeroes key material.
func (r *AccountRoom) Stop() {
	r.mu.Lock()
	if r.stopped {
		r.mu.Unlock()
		return
	}
	r.stopped = true
	sub := r.sub
	r.sub = nil
	r.mu.Unlock()
	if sub != nil {
		sub.Stop()
	}
}
