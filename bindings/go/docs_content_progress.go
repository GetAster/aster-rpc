//go:build cgo

package aster

/*
#include "aster_ffi.h"
*/
import "C"

import "context"

const ASTER_STATUS_CONTENT_PENDING = C.ASTER_STATUS_CONTENT_PENDING

// ContentProgress reads the download state of a query entry or pending error's hash/length.
func (d *Doc) ContentProgress(ctx context.Context, entry DocEntry) (ContentProgress, error) {
	var a cArena
	defer a.free()
	ev, err := startOp(ctx, d.runtime, "aster_doc_content_progress", func(op *C.aster_operation_t) C.int32_t {
		return C.aster_doc_content_progress(C.uint64_t(d.runtime.handle), C.uint64_t(d.handle), a.str(string(entry.ContentHash)), C.uint64_t(entry.ContentLen), 0, op)
	})
	if err != nil {
		return ContentProgress{}, err
	}
	payload, err := expectDocEvent(d.runtime, ev, ASTER_EVENT_DOC_GET, "content progress")
	if err != nil {
		return ContentProgress{}, err
	}
	return parseContentProgress(payload)
}

// WatchContent streams changes until complete, no_provider, failure or context cancellation.
// The error channel closes without an error on normal completion or cancellation.
// Cancel the context when abandoning the stream to release its goroutine.
func (d *Doc) WatchContent(ctx context.Context, entry DocEntry) (<-chan ContentProgress, <-chan error) {
	return watchContent(ctx, func(ctx context.Context) (ContentProgress, error) { return d.ContentProgress(ctx, entry) })
}
