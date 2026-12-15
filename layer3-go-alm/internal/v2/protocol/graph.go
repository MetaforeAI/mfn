package protocol

import (
	"github.com/mfn/layer3_alm/internal/v2/contracts"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

func decodeNeighborhood(body []byte) (any, error) {
	return decoded(body, contracts.DefaultNeighborhood(), contracts.Neighborhood.Validate)
}

// decodeObserve: every field is required, unknown fields and nulls refuse.
func decodeObserve(body []byte) (any, error) {
	var value contracts.Observe
	if jsonx.Decode(body, &value, true) != nil || value.Validate() != nil {
		return nil, Error("invalid_request", false)
	}
	return value, nil
}

// decodeLinks: memory_ids is required, unknown fields and nulls refuse.
func decodeLinks(body []byte) (any, error) {
	var value contracts.Links
	if jsonx.Decode(body, &value, true) != nil || value.Validate() != nil {
		return nil, Error("invalid_request", false)
	}
	return value, nil
}
