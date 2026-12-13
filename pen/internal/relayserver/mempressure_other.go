//go:build !linux

package relayserver

func platformMemoryTight() bool { return false }

