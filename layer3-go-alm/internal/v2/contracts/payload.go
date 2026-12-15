package contracts

// VectorSpace is part of the pool descriptor every layer is given by pool.put. Layer 3
// keeps it so the descriptor stays one value across owners; it holds no vector.
type VectorSpace struct {
	ID         string `json:"id"`
	Dimensions uint64 `json:"dimensions"`
	Mode       string `json:"mode"`
}

func DefaultSpace() VectorSpace { return VectorSpace{"caller-patterns", 256, "caller"} }

func (s VectorSpace) Validate() error {
	if !Identifier(s.ID) || s.Dimensions == 0 || s.Dimensions > 8192 || s.Mode != "caller" {
		return ErrRecord
	}
	return nil
}

type PoolPut struct {
	VectorSpace *VectorSpace `json:"vector_space"`
	Capacity    uint64       `json:"capacity"`
}

// Descriptor is a pool's settings; capacity bounds the nodes layer 3 keeps in it.
type Descriptor struct {
	VectorSpace VectorSpace `json:"vector_space"`
	Capacity    uint64      `json:"capacity"`
}

func (p PoolPut) Resolve() (Descriptor, error) {
	space := DefaultSpace()
	if p.VectorSpace != nil {
		space = *p.VectorSpace
	}
	if p.Capacity == 0 {
		return Descriptor{}, ErrRecord
	}
	return Descriptor{space, p.Capacity}, space.Validate()
}

type MemoryRef struct {
	MemoryID string `json:"memory_id"`
}
type OperationGet struct {
	OperationID string `json:"operation_id"`
}
type CheckpointRef struct {
	LeaseID string `json:"lease_id"`
}
type Empty struct{}

type Page struct {
	After *string `json:"after"`
	TopK  uint64  `json:"top_k"`
}

func (p Page) Validate() error {
	if p.TopK == 0 || p.TopK > 100 || p.After != nil && !Identifier(*p.After) {
		return ErrRecord
	}
	return nil
}
