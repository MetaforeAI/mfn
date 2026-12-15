package contracts

import (
	"errors"
	"math"
	"strconv"
	"testing"
)

func uint64Ptr(v uint64) *uint64 { return &v }
func stringPtr(v string) *string { return &v }

func subjectStr(offset uint64) string { return strconv.FormatUint(SubjectIDBase+offset, 10) }

func TestSubjectIDRangeAndValidation(t *testing.T) {
	if SubjectIDBase != 1<<62 {
		t.Fatalf("SubjectIDBase = %d, want %d", SubjectIDBase, uint64(1)<<62)
	}
	if IsSubjectID(0) || IsSubjectID(1) || IsSubjectID(SubjectIDBase-1) {
		t.Fatal("ID below SubjectIDBase classified as subject")
	}
	if !IsSubjectID(SubjectIDBase) || !IsSubjectID(math.MaxUint64) {
		t.Fatal("ID in [2^62, 2^64) not classified as subject")
	}
	if SubjectID(strconv.FormatUint(SubjectIDBase-1, 10)) || SubjectID("0") || SubjectID("04611686018427387904") {
		t.Fatal("invalid subject string accepted")
	}
	if !SubjectID(subjectStr(0)) || !SubjectID(strconv.FormatUint(math.MaxUint64, 10)) {
		t.Fatal("valid subject string rejected")
	}
}

func TestNeighborhoodAndLinksNowUSValidation(t *testing.T) {
	n := DefaultNeighborhood()
	n.Seeds = []Seed{{MemoryID: "1", Cue: 0.5}}
	if err := n.Validate(); err != nil {
		t.Fatalf("omitted now_us rejected: %v", err)
	}
	n.NowUS = uint64Ptr(1_683_504_000_000_000)
	if err := n.Validate(); err != nil {
		t.Fatalf("positive now_us rejected: %v", err)
	}
	n.NowUS = uint64Ptr(0)
	if err := n.Validate(); err == nil {
		t.Fatal("neighborhood accepted now_us=0")
	}
	l := Links{MemoryIDs: []string{"1", "2"}}
	if err := l.Validate(); err != nil {
		t.Fatalf("links omitted now_us rejected: %v", err)
	}
	l.NowUS = uint64Ptr(1_683_504_000_000_000)
	if err := l.Validate(); err != nil {
		t.Fatalf("links positive now_us rejected: %v", err)
	}
	l.NowUS = uint64Ptr(0)
	if err := l.Validate(); err == nil {
		t.Fatal("links accepted now_us=0")
	}
}

func TestNeighborhoodAndLinksDecayValidation(t *testing.T) {
	if FlatDecay(nil) || FlatDecay(stringPtr(DecayDefault)) || !FlatDecay(stringPtr(DecayFlat)) {
		t.Fatal("FlatDecay returned unexpected result")
	}
	for _, mode := range []*string{nil, stringPtr(DecayDefault), stringPtr(DecayFlat)} {
		n := DefaultNeighborhood()
		n.Seeds = []Seed{{MemoryID: "1", Cue: 0.5}}
		n.Decay = mode
		if err := n.Validate(); err != nil {
			t.Fatalf("neighborhood rejected valid decay %v: %v", mode, err)
		}
		l := Links{MemoryIDs: []string{"1", "2"}, Decay: mode}
		if err := l.Validate(); err != nil {
			t.Fatalf("links rejected valid decay %v: %v", mode, err)
		}
	}
	for _, raw := range []string{"", "none", "FLAT", "Default", "off"} {
		n := DefaultNeighborhood()
		n.Seeds = []Seed{{MemoryID: "1", Cue: 0.5}}
		n.Decay = stringPtr(raw)
		if err := n.Validate(); !errors.Is(err, ErrRecord) {
			t.Fatalf("neighborhood accepted decay %q: %v", raw, err)
		}
		l := Links{MemoryIDs: []string{"1", "2"}, Decay: stringPtr(raw)}
		if err := l.Validate(); !errors.Is(err, ErrRecord) {
			t.Fatalf("links accepted decay %q: %v", raw, err)
		}
	}
}

func observeWithSubjects(arrived []string, subjects []SubjectBinding) Observe {
	return Observe{
		OccurredAtUS: 1000,
		Session:      Session{Kind: "chat", ID: "s1"},
		Arrived:      arrived,
		Previous:     []string{},
		Fired:        []Fired{},
		Subjects:     subjects,
	}
}

func subjectBatch(count int) []string {
	ids := make([]string, 0, count)
	for i := 0; i < count; i++ {
		ids = append(ids, subjectStr(uint64(i)))
	}
	return ids
}

func TestObserveSubjectsValidationAcceptsValidShapes(t *testing.T) {
	valid := []Observe{
		observeWithSubjects([]string{"1", "2"}, nil),
		observeWithSubjects([]string{"1", "2"}, []SubjectBinding{}),
		observeWithSubjects([]string{"1", "2"}, []SubjectBinding{{MemoryID: "1", SubjectIDs: []string{}}}),
		observeWithSubjects([]string{"1", "2"}, []SubjectBinding{
			{MemoryID: "1", SubjectIDs: subjectBatch(MaxSubjectsPerMemory)},
			{MemoryID: "2", SubjectIDs: []string{subjectStr(0), strconv.FormatUint(math.MaxUint64, 10)}},
		}),
	}
	for index, item := range valid {
		if err := item.Validate(); err != nil {
			t.Fatalf("valid case %d rejected: %v", index, err)
		}
	}
}

func TestObserveSubjectsValidationRefusesInvalidShapes(t *testing.T) {
	belowBase := strconv.FormatUint(SubjectIDBase-1, 10)
	s0, s1 := subjectStr(0), subjectStr(1)
	invalid := []Observe{
		observeWithSubjects([]string{"1"}, []SubjectBinding{{MemoryID: "2", SubjectIDs: []string{s0}}}),
		observeWithSubjects([]string{"1", "2"}, []SubjectBinding{
			{MemoryID: "1", SubjectIDs: []string{s0}},
			{MemoryID: "1", SubjectIDs: []string{s1}},
		}),
		observeWithSubjects([]string{"1"}, []SubjectBinding{
			{MemoryID: "1", SubjectIDs: []string{s0}},
			{MemoryID: "2", SubjectIDs: []string{s1}},
		}),
		observeWithSubjects([]string{"1"}, []SubjectBinding{{MemoryID: "1", SubjectIDs: subjectBatch(MaxSubjectsPerMemory + 1)}}),
		observeWithSubjects([]string{"1"}, []SubjectBinding{{MemoryID: "1", SubjectIDs: []string{s0, s0}}}),
		observeWithSubjects([]string{"1"}, []SubjectBinding{{MemoryID: "1", SubjectIDs: []string{belowBase}}}),
		observeWithSubjects([]string{"1"}, []SubjectBinding{{MemoryID: "1", SubjectIDs: []string{"1"}}}),
		observeWithSubjects([]string{"1"}, []SubjectBinding{{MemoryID: "1", SubjectIDs: []string{"0"}}}),
		observeWithSubjects([]string{s0}, []SubjectBinding{{MemoryID: s0, SubjectIDs: []string{s0}}}),
	}
	for index, item := range invalid {
		if err := item.Validate(); err == nil {
			t.Fatalf("invalid case %d accepted: %+v", index, item.Subjects)
		}
	}
}
