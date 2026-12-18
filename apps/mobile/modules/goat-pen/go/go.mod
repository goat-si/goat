module github.com/goat-si/goat/apps/mobile/modules/goat-pen/go

go 1.26.0

require (
	github.com/coder/websocket v1.8.16
	github.com/goat-si/goat/apps/pen v0.0.0
)

require (
	github.com/flynn/noise v1.1.0 // indirect
	golang.org/x/crypto v0.60.0 // indirect
	golang.org/x/mobile v0.0.0-20261117202452-47699113848a // indirect
	golang.org/x/mod v0.43.0 // indirect
	golang.org/x/net v0.63.0 // indirect
	golang.org/x/sync v0.25.0 // indirect
	golang.org/x/sys v0.51.0 // indirect
	golang.org/x/tools v0.53.0 // indirect
)

replace github.com/goat-si/goat/apps/pen => ../../../../../pen

tool golang.org/x/mobile/cmd/gobind
