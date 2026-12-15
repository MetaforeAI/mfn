//go:build race

package owner

// checkpointBudgetScale stretches timing bounds: the race detector slows the checkpoint
// builder several times, so the scheduler's 5 s deadline is not what such a run measures.
const checkpointBudgetScale = 12
