package state

// GOAT 2 (lane R-D): every name that sets Pen 2 apart from GOAT v1 Pen on one machine, and the
// release node apart from the GOAT 2 (Dev) node (owner 2026-11-29: Dev runs with home
// ~/.goat2-dev/pen and service si.goat.goat2.dev.pen, so a Dev build never takes the release
// identity). v1 Pen keeps ~/.pen, ~/.ssh/pen, ~/.local/bin/pen, si.goat.pen and pen.service.

import "fmt"

// Channel is "" for a release build or "dev" for GOAT 2 (Dev), set when linking:
//
//	go build -ldflags "-X github.com/goat-si/goat/apps/pen/internal/state.Channel=dev"
var Channel = ""

// CheckChannel refuses a build linked with any other channel, so a typo never makes a third node.
func CheckChannel() error {
	if Channel != "" && Channel != "dev" {
		return fmt.Errorf("this goat2-pen was built for channel %q; only \"\" (release) and \"dev\" exist", Channel)
	}
	if Channel == "dev" && TextBinary != "goat2-dev-pen" {
		return fmt.Errorf("this Dev build still names goat2-pen in its texts; build it with pen/scripts/build.sh or pen/scripts/devbuild.sh, which rewrite them")
	}
	return nil
}

// TextBinary is the command name the program's texts (advice, messages, generated files, dashboard
// answers) use. A Dev binary is built from a copy of pen/ in which scripts/devsrc.sh rewrote every
// "goat2-pen " in Go strings, this constant included, to "goat2-dev-pen ", so no Dev text ever tells a
// person to run the release node's command (review of c2a49ec87ac, findings 1 and 2); CheckChannel
// refuses a Dev-linked binary whose texts were not rewritten.
const TextBinary = "goat2-pen" + ""

// product is the data folder name without its dot: goat2 or goat2-dev (the app's ~/.goat2, ~/.goat2-dev).
func product() string {
	if Channel == "dev" {
		return "goat2-dev"
	}
	return "goat2"
}

// HomeDirParts is the default state folder under the home folder: .goat2/pen or .goat2-dev/pen.
func HomeDirParts() []string { return []string{"." + product(), "pen"} }

// LaunchdLabel is the launchd job: si.goat.goat2.pen or si.goat.goat2.dev.pen.
func LaunchdLabel() string {
	if Channel == "dev" {
		return "si.goat.goat2.dev.pen"
	}
	return "si.goat.goat2.pen"
}

// SystemdUnit is the systemd user unit: goat2-pen.service or goat2-dev-pen.service.
func SystemdUnit() string { return product() + "-pen.service" }

// TaskPrefix starts the Windows logon task name: goat2-pen- or goat2-dev-pen-.
func TaskPrefix() string { return product() + "-pen-" }

// SSHDirName is the folder under ~/.ssh for the ssh_config and known_hosts: goat2-pen or goat2-dev-pen.
func SSHDirName() string { return product() + "-pen" }

// SSHAlias starts every ssh host alias Pen 2 writes: goat2-pen-<name> or goat2-dev-pen-<name>. v1 Pen
// owns pen-*, and Pen 2's Include comes first in ~/.ssh/config, so a shared prefix would take v1's
// hosts over (review of f24f9614e04, finding 1).
func SSHAlias() string { return product() + "-pen-" }

// Binary is the installed executable name: goat2-pen or goat2-dev-pen.
func Binary() string { return product() + "-pen" }

// Proto is the protocol tag every domain-separation string starts with: goat2-pen (session prologue
// goat2-pen/1, records goat2-pen-mesh/1, service MAC goat2-pen-svc/1) or goat2-dev-pen in a Dev build. A
// Dev node therefore completes no handshake, accepts no record or card and proves no service delivery of
// the release node and the other way round, whatever path (invite, account login, sync) brings them
// together (review of 82498b729b2, finding 1).
func Proto() string { return product() + "-pen" }

// Env names one of this build's environment variables: GOAT2_PEN_<name>, or GOAT2_DEV_PEN_<name> in a Dev
// build. Each channel reads and sets only its own, so a setting meant for one node (its home, ssh folder,
// host keys, relays, service mode) never reaches the other (reviews of e3ba01cca05 finding 3 and of
// 82498b729b2 finding 4).
func Env(name string) string {
	if Channel == "dev" {
		return "GOAT2_DEV_PEN_" + name
	}
	return "GOAT2_PEN_" + name
}

// HomeEnv names the variable that moves the state folder: GOAT2_PEN_HOME or GOAT2_DEV_PEN_HOME.
func HomeEnv() string { return Env("HOME") }

// TokenPrefix starts every invite token: goat2pen1_ or goat2devpen1_. A node refuses the other
// channel's invites, so a Dev invite can never replace a release mesh (review finding 1).
func TokenPrefix() string {
	if Channel == "dev" {
		return "goat2devpen1_"
	}
	return "goat2pen1_"
}

// channelName is what a state folder's channel marker holds.
func channelName() string {
	if Channel == "dev" {
		return "dev"
	}
	return "release"
}
