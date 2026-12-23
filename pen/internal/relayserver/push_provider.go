package relayserver

import (
	"context"
	"time"
)

// Push delivery adapters (APNs HTTP/2, FCM HTTP v1) implement PushProvider. The relay hands them a
// PushMessage that holds only generic alert copy and opaque identifiers: no chat text, bot names or
// approval arguments ever reach an adapter, so none can reach Apple or Google.

// Push notification kinds a host may ring.
const (
	PushKindBotReply      = "bot_reply"
	PushKindNeedsYou      = "needs_you"
	PushKindTurnCompleted = "turn_completed"
	PushKindTurnFailed    = "turn_failed"
	// PushKindDismiss is a silent badge sync after a thread's phone alerts went stale (N-2): no
	// alert copy, never coalesced; it needs a threadId and a badgeHint.
	PushKindDismiss = "dismiss"
)

// ValidPushKind reports whether kind is a supported doorbell notification kind.
func ValidPushKind(kind string) bool {
	switch kind {
	case PushKindBotReply, PushKindNeedsYou, PushKindTurnCompleted, PushKindTurnFailed, PushKindDismiss:
		return true
	default:
		return false
	}
}

// Push device platforms and gateway environments (the phone's goat2-mobile-transport svc/push.rs uses the same strings).
const (
	PushPlatformIOS     = "ios"
	PushPlatformAndroid = "android"
	PushEnvProduction   = "production"
	PushEnvSandbox      = "sandbox"
)

// PushMessage is one generic doorbell notification.
type PushMessage struct {
	// Kind is PushKindBotReply or PushKindNeedsYou; adapters pick the Android channel from it.
	Kind string
	// EventID is the host's opaque random event id, copied into the data payload.
	EventID string
	// Title and Body are the relay's fixed alert copy for Kind.
	Title string
	Body  string
	// Badge, when non-nil, is the app icon badge count (0..=1_000_000).
	Badge *int
	// TTL is how long the gateway may hold the notification for an offline device (> 0).
	TTL time.Duration
	// CollapseID, when set, lets the OS replace an earlier notification with the same id.
	CollapseID string
	// Optional opaque routing identifiers (never chat text or display names) so the mobile client
	// can suppress foreground alerts for the active thread and deep-link on tap.
	ThreadID      string
	BotID         string
	EnvironmentID string
	// Sealed, when set, is all the adapters send besides the neutral fallback copy, the TTL and a clear's badge.
	Sealed *PushSealedEnvelope
}

// PushTarget is one registered device.
type PushTarget struct {
	Platform    string // PushPlatformIOS or PushPlatformAndroid
	Environment string // PushEnvProduction or PushEnvSandbox (APNs host; FCM ignores it)
	Token       string // APNs device token or FCM registration token; never logged
}

// PushOutcome is what an adapter learned from the gateway.
type PushOutcome int

const (
	// PushDelivered: the gateway accepted the notification.
	PushDelivered PushOutcome = iota
	// PushTokenGone: the gateway says the token is dead (APNs 410 or 400 BadDeviceToken /
	// Unregistered, FCM 404 or UNREGISTERED); the relay prunes the registration.
	PushTokenGone
	// PushFailed: any other failure (network, auth, 429, 5xx); the registration stays.
	PushFailed
)

// PushProvider delivers to one platform. Send must be safe for concurrent use, must honor ctx,
// and its error text must never contain the device token, credentials or the payload.
type PushProvider interface {
	Send(ctx context.Context, t PushTarget, m PushMessage) (PushOutcome, error)
}
