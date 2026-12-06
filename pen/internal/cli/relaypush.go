package cli

import (
	"errors"
	"fmt"
	"io"
	"strings"

	"github.com/goat-si/goat/apps/pen/internal/relayserver"
)

// Push delivery secrets come only from these variables (file paths for key material), read when
// the relay starts. With none set the relay serves no /v1/push/* routes.
const (
	envAPNsKeyPath   = "PEN_APNS_KEY_PATH"
	envAPNsKeyID     = "PEN_APNS_KEY_ID"
	envAPNsTeamID    = "PEN_APNS_TEAM_ID"
	envAPNsTopic     = "PEN_APNS_TOPIC"
	envFCMCredsPath  = "PEN_FCM_CREDENTIALS_PATH"
	envFCMProjectID  = "PEN_FCM_PROJECT_ID"
	envPushStorePath = "PEN_PUSH_STORE_PATH"
)

// pushFromEnv builds the relay's push service from the PEN_* variables. It returns nil when no
// push variable is set. A half-configured provider or unreadable key material is an error, so a
// relay never runs believing it delivers when it cannot. Messages name variables, never values.
func pushFromEnv(getenv func(string) string, log io.Writer) (*relayserver.PushService, error) {
	get := func(k string) string { return strings.TrimSpace(getenv(k)) }
	providers := map[string]relayserver.PushProvider{}

	apns := []string{envAPNsKeyPath, envAPNsKeyID, envAPNsTeamID, envAPNsTopic}
	var set, missing []string
	for _, k := range apns {
		if get(k) != "" {
			set = append(set, k)
		} else {
			missing = append(missing, k)
		}
	}
	if len(set) > 0 && len(missing) > 0 {
		return nil, fmt.Errorf("APNs push needs %s (missing %s)", strings.Join(apns, ", "), strings.Join(missing, ", "))
	}
	if len(set) == len(apns) {
		key, err := relayserver.LoadAPNsKeyFile(get(envAPNsKeyPath))
		if err != nil {
			return nil, fmt.Errorf("%s: %w", envAPNsKeyPath, err)
		}
		p, err := relayserver.NewAPNsProvider(relayserver.APNsConfig{KeyPEM: key, KeyID: get(envAPNsKeyID),
			TeamID: get(envAPNsTeamID), Topic: get(envAPNsTopic)})
		if err != nil {
			return nil, fmt.Errorf("APNs push: %w", err)
		}
		providers[relayserver.PushPlatformIOS] = p
	}

	if path := get(envFCMCredsPath); path != "" {
		creds, err := relayserver.LoadFCMCredentialsFile(path)
		if err != nil {
			return nil, fmt.Errorf("%s: %w", envFCMCredsPath, err)
		}
		p, err := relayserver.NewFCMProvider(relayserver.FCMConfig{CredentialsJSON: creds, ProjectID: get(envFCMProjectID)})
		if err != nil {
			return nil, fmt.Errorf("FCM push: %w", err)
		}
		providers[relayserver.PushPlatformAndroid] = p
	} else if get(envFCMProjectID) != "" {
		return nil, errors.New("FCM push: " + envFCMProjectID + " needs " + envFCMCredsPath)
	}

	store := get(envPushStorePath)
	if len(providers) == 0 && store == "" {
		return nil, nil
	}
	// Device ownership and delete tombstones are what stop hijack and replay; a delivering relay
	// must keep them across restarts and crashes.
	if len(providers) > 0 && store == "" {
		return nil, errors.New("push delivery needs " + envPushStorePath + " (device ownership and replay state must survive a restart)")
	}
	ps, err := relayserver.NewPushService(relayserver.PushConfig{Providers: providers, StorePath: store, Log: log})
	if err != nil {
		return nil, err
	}
	if log != nil {
		fmt.Fprintf(log, "goat2-pen relay: push on (apns=%t fcm=%t persistent=%t)\n",
			providers[relayserver.PushPlatformIOS] != nil, providers[relayserver.PushPlatformAndroid] != nil, store != "")
	}
	return ps, nil
}
