package owner

import (
	"encoding/json"
	"errors"
	"time"

	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
	"github.com/mfn/layer3_alm/internal/v2/protocol"
)

func (e *Engine) Execute(r protocol.Request, deadline time.Time) protocol.Response {
	if err := e.enter(deadline); err != nil {
		return rejection(r.RequestID, err)
	}
	defer e.leave()
	var response protocol.Response
	var err error
	if r.Mutation {
		response, err = e.mutate(r, deadline)
	} else {
		response, err = e.read(r, deadline)
	}
	if err != nil {
		return rejection(r.RequestID, err)
	}
	return response
}

func rejection(id string, err error) protocol.Response {
	var wire *protocol.WireError
	if !errors.As(err, &wire) {
		code := "unavailable"
		switch {
		case errors.Is(err, fault.NotFound), errors.Is(err, fault.Conflict), errors.Is(err, fault.Capacity), errors.Is(err, fault.Overloaded), errors.Is(err, fault.ReceiptCapacity), errors.Is(err, fault.Deadline), errors.Is(err, fault.Paused), errors.Is(err, fault.Closed), errors.Is(err, fault.WriterFailed):
			code = err.Error()
		case errors.Is(err, contracts.ErrRecord):
			code = "invalid_request"
		}
		wire = protocol.Error(code, code == "unavailable" || fault.Retryable(err))
	}
	return protocol.Response{Version: 2, RequestID: id, Status: "error", Error: wire}
}

func encoded(value any) ([]byte, error) { return jsonx.Encode(value, jsonx.MaxBytes) }

func (e *Engine) read(r protocol.Request, deadline time.Time) (protocol.Response, error) {
	var result json.RawMessage
	var err error
	switch r.Operation {
	case "ping":
		result, err = encoded(map[string]uint8{"layer": 3, "protocol_version": 2})
	case "health.get":
		result, err = e.health(deadline)
	case "stats.get":
		result, err = e.stats(deadline)
	case "pool.get":
		result, err = e.state.Pool(*r.PoolID, deadline)
	case "pool.list":
		result, err = e.state.Pools(r.Action.(contracts.Page), deadline)
	case "internal.graph.links":
		q := r.Action.(contracts.Links)
		result, err = e.state.Links(*r.PoolID, q, readNow(q.NowUS), deadline)
	case "internal.graph.neighborhood":
		q := r.Action.(contracts.Neighborhood)
		result, err = e.state.Neighborhood(*r.PoolID, q, readNow(q.NowUS), deadline)
	case "operation.get":
		return e.operation(r, deadline)
	default:
		result, err = e.control(r, deadline)
	}
	return protocol.Response{Version: 2, RequestID: r.RequestID, Status: "ok", Result: result}, err
}

func readNow(override *uint64) uint64 {
	if override != nil {
		return *override
	}
	return uint64(time.Now().UnixMicro())
}
