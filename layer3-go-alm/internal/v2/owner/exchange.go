package owner

import (
	"time"

	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
	"github.com/mfn/layer3_alm/internal/v2/protocol"
)

func (e *Engine) Exchange(body []byte, first time.Time) ([]byte, time.Time, error) {
	deadline := first.Add(5 * time.Second)
	inUse := e.cpu.Add(1)
	defer e.cpu.Add(-1)
	if inUse > 4 {
		return nil, deadline, fault.Overloaded
	}
	request, id, err := protocol.Decode(body, uint64(time.Now().UnixMicro()))
	if id == "" {
		return nil, deadline, err
	}
	var response protocol.Response
	if err != nil {
		response = rejection(id, err)
	} else {
		deadline = request.Deadline(first)
		response = e.Execute(request, deadline)
	}
	result, err := jsonx.Encode(response, jsonx.MaxBytes)
	if err != nil {
		fallback := protocol.Response{Version: 2, RequestID: response.RequestID, Status: "error", Error: protocol.Error("response_too_large", false), Receipts: response.Receipts}
		result, err = jsonx.Encode(fallback, jsonx.MaxBytes)
		if err != nil {
			return nil, deadline, err
		}
	}
	return result, deadline, nil
}
