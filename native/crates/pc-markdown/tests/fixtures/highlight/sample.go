// Package main is a sample.
package main

import (
	"context"
	"fmt"
	"strings"
)

type Server struct {
	Name  string `json:"name"`
	Port  int
	ready chan struct{}
}

type Handler interface {
	Serve(ctx context.Context, req *Request) (Response, error)
}

const (
	MaxConn = 1 << 10
	Ratio   = 0.75
)

func (s *Server) Start(ctx context.Context, opts ...Option) error {
	var wg sync.WaitGroup
	for i, o := range opts {
		if err := o(s); err != nil {
			return fmt.Errorf("option %d: %w", i, err)
		}
	}
	go func() {
		defer wg.Done()
		select {
		case <-ctx.Done():
			return
		case s.ready <- struct{}{}:
		}
	}()
	r := 'x'
	raw := `multi
line`
	_ = strings.Repeat(string(r), 3) + raw
	return nil
}

func main() { fmt.Println(MaxConn, Ratio, nil, true) }
