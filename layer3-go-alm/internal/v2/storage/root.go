package storage

import (
	"github.com/mfn/layer3_alm/internal/v2/fault"
	"github.com/mfn/layer3_alm/internal/v2/intent"
	"github.com/mfn/layer3_alm/internal/v2/jsonx"
)

// MaxRootBytes bounds manifest.v2.json and every lease file, for the writer and the reader.
const MaxRootBytes = 1024 * 1024

// MaxSealedSegments bounds the sealed segments a seal leaves in the manifest. At the bound a seal
// adds none: admin.snapshot merges instead, a pin answers capacity, the writer keeps appending
// to its active segment and a merge captures without sealing. The scheduler merges well before
// it (owner checkpointPolicy.segments).
const MaxSealedSegments = 256

// MaxRetiredFiles bounds the retired list a publication may leave; past it the publication
// answers capacity and changes nothing.
const MaxRetiredFiles = 512

// decodeRoot is the one reader of a published root (the manifest or a lease): at most
// MaxRootBytes, then the shared strict JSON bounds (65,536 nodes, depth 32, 8,192 items).
func decodeRoot(data []byte, target any) error {
	if len(data) > MaxRootBytes || jsonx.Decode(data, target, true) != nil {
		return fault.Corrupt
	}
	return nil
}

// encodeManifest is the one writer of a manifest: it encodes the body and reads the bytes back
// with decodeRoot, so a manifest the reader would refuse is never written (capacity instead).
func encodeManifest(body ManifestBody) (Manifest, []byte, error) {
	m, err := makeManifest(body)
	if err != nil {
		return Manifest{}, nil, err
	}
	data, err := jsonx.Encode(m, MaxRootBytes)
	if err != nil {
		return Manifest{}, nil, fault.Capacity
	}
	var back Manifest
	if decodeRoot(data, &back) != nil || back.validate() != nil {
		return Manifest{}, nil, fault.Capacity
	}
	return m, data, nil
}

// encodeLease seals a lease with its checksum and encodes it under the same rule.
func encodeLease(lease Lease) (Lease, []byte, error) {
	lease.SHA256 = [32]byte{}
	hash, err := intent.TypedHash(lease)
	if err != nil {
		return Lease{}, nil, err
	}
	lease.SHA256 = hash
	data, err := jsonx.Encode(lease, MaxRootBytes)
	if err != nil {
		return Lease{}, nil, fault.Capacity
	}
	var back Lease
	if decodeRoot(data, &back) != nil || back.validate() != nil {
		return Lease{}, nil, fault.Capacity
	}
	return lease, data, nil
}
