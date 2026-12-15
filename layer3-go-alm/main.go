// MFN Layer 3: the canonical v2 ALM native owner. No implicit pools or v1 service.
package main

import (
	"context"
	"fmt"
	"os"
	"os/signal"
	"syscall"

	almruntime "github.com/mfn/layer3_alm/internal/v2/runtime"
)

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, "ALM native failed:", err)
		os.Exit(1)
	}
}

func run() error {
	config, err := almruntime.Load()
	if err != nil {
		return err
	}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()
	return almruntime.Run(ctx, config)
}
