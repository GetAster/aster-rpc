//go:build cgo

package aster

/*
#include <stdint.h>
#include <stddef.h>

#include "aster_ffi.h"
*/
import "C"

import (
	"encoding/json"
	"fmt"
	"sync"
	"time"
	"unsafe"
)

// Attempt outcomes in CallAttempt.Outcome.
const (
	AttemptOK         = "ok"
	AttemptFailed     = "failed"
	AttemptDialFailed = "dial_failed"
	AttemptRefused    = "refused"
	AttemptDraining   = "draining"
	AttemptAmbiguous  = "ambiguous"
)

// CallAttempt is one try of a call: the node, how it ended and how long it
// took.
type CallAttempt struct {
	Node    string        // node id (64 hex)
	Outcome string        // one of the Attempt* constants
	Elapsed time.Duration // millisecond resolution
}

// CallReport records which node served a call and each attempt (Rust
// aster::connect::CallReport). Pass it with WithReport; read it after the
// call returns. Each call clears it first. A channel over one connection
// fills it too (one attempt when the call did not retry). Close it when done. Safe for concurrent use.
type CallReport struct {
	mu sync.Mutex
	h  uint64
}

// NewCallReport makes an empty report (aster_call_report_new).
func NewCallReport() (*CallReport, error) {
	if err := acceptABI(); err != nil {
		return nil, err
	}
	var h C.aster_call_report_t
	if err := ffiStatus(func() C.int32_t { return C.aster_call_report_new(&h) }); err != nil {
		return nil, fmt.Errorf("aster_call_report_new: %w", err)
	}
	return &CallReport{h: uint64(h)}, nil
}

func (r *CallReport) handle() uint64 {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.h
}

// Close frees the report. A closed report cannot be used again.
func (r *CallReport) Close() error {
	r.mu.Lock()
	h := r.h
	r.h = 0
	r.mu.Unlock()
	if h == 0 {
		return nil
	}
	return wrapCall("aster_call_report_free", func() C.int32_t { return C.aster_call_report_free(C.aster_call_report_t(h)) })
}

type reportJSON struct {
	ServedBy *string `json:"served_by"`
	Attempts []struct {
		Node      string `json:"node"`
		Outcome   string `json:"outcome"`
		ElapsedMs uint64 `json:"elapsed_ms"`
	} `json:"attempts"`
}

func (r *CallReport) read() (served string, attempts []CallAttempt, err error) {
	h := r.handle()
	if h == 0 {
		return "", nil, fmt.Errorf("call report is closed: %w", ErrInvalidArgument)
	}
	var p *C.uint8_t
	var n C.uint32_t
	var buf C.aster_buffer_t
	if err := ffiStatus(func() C.int32_t { return C.aster_call_report_json(C.aster_call_report_t(h), &p, &n, &buf) }); err != nil {
		return "", nil, fmt.Errorf("aster_call_report_json: %w", err)
	}
	// The report is process-global: its buffer is released with runtime 0.
	defer C.aster_call_buffer_release(0, buf)
	var j reportJSON
	if err := json.Unmarshal(C.GoBytes(unsafe.Pointer(p), C.int(n)), &j); err != nil {
		return "", nil, fmt.Errorf("call report: %w", err)
	}
	if j.ServedBy != nil {
		served = *j.ServedBy
	}
	for _, a := range j.Attempts {
		attempts = append(attempts, CallAttempt{Node: a.Node, Outcome: a.Outcome, Elapsed: time.Duration(a.ElapsedMs) * time.Millisecond})
	}
	return served, attempts, nil
}

// ServedBy is the id (64 hex) of the node that served the call, "" when the
// call was not served through selection or failed.
func (r *CallReport) ServedBy() string {
	s, _, _ := r.read()
	return s
}

// Attempts lists each try of the last call, in order; empty for a call on a
// single connection.
func (r *CallReport) Attempts() []CallAttempt {
	_, a, _ := r.read()
	return a
}
