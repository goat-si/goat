//go:build windows

package cli

import "context"

func watchReloadSignal(ctx context.Context, _ func()) {
	<-ctx.Done()
}
