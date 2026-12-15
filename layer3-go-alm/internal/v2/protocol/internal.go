package protocol

// internal operations are reached only by the coordinator.
var internal = map[string]capability{
	"internal.experience.observe": {true, true},
	"internal.graph.links":        {false, true},
	"internal.graph.neighborhood": {false, true},
}

func InternalCapabilities() []string {
	return []string{"internal.experience.observe", "internal.graph.links", "internal.graph.neighborhood"}
}

func internalAction(e Envelope) (any, bool, error) {
	switch e.Operation {
	case "internal.experience.observe":
		value, err := decodeObserve(e.Payload)
		return value, true, err
	case "internal.graph.links":
		value, err := decodeLinks(e.Payload)
		return value, true, err
	case "internal.graph.neighborhood":
		value, err := decodeNeighborhood(e.Payload)
		return value, true, err
	default:
		return nil, false, nil
	}
}
