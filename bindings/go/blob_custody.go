//go:build cgo

package aster

/*
#include "aster_ffi.h"
*/
import "C"

import (
	"context"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"fmt"
	"sync"
)

// BlobCustodyScope temporarily protects multiple Raw or HashSeq roots from GC,
// including roots not yet present locally. It creates no persistent tags.
// Close seals new submissions; accepted scoped operations retain all custody
// guards and their runtime until native work and terminal delivery finish.
type BlobCustodyScope struct {
	runtime *Runtime
	handle  uint64
	mu      sync.Mutex
	closed  bool
}

// NewCustodyScope creates an owned temporary retention scope. Close it when
// host-side verification is finished or persistent named retention is committed.
func (b *Blobs) NewCustodyScope() (*BlobCustodyScope, error) {
	rt := b.runtime.retain()
	var handle C.uint64_t
	if err := wrapCall("aster_blobs_custody_new", func() C.int32_t {
		return C.aster_blobs_custody_new(C.uint64_t(rt.handle), C.uint64_t(b.node.handle), &handle)
	}); err != nil {
		_ = rt.release()
		return nil, err
	}
	return &BlobCustodyScope{runtime: rt, handle: uint64(handle)}, nil
}

// Close releases this temporary scope. Accepted operations keep their guards;
// new operations fail. A native close error preserves ownership for retry.
func (s *BlobCustodyScope) Close() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closed {
		return nil
	}
	status, statusMsg := ffiCall(func() C.int32_t { return C.aster_blob_custody_free(C.uint64_t(s.runtime.handle), C.uint64_t(s.handle)) })
	if status != C.ASTER_STATUS_NOT_FOUND && status != C.ASTER_STATUS_ALREADY_CLOSED {
		if err := wrapStatusMsg("aster_blob_custody_free", status, statusMsg); err != nil {
			return err
		}
	}
	s.closed = true
	return s.runtime.release()
}

// awaitCustodyOp keeps registration until native cancellation/commit chooses
// the sole terminal event. Success already committed wins racing cancellation.
// The caller retains the runtime through this payload copy and buffer release.
func awaitCustodyOp(ctx context.Context, rt *Runtime, op uint64, expected EventKind, what string) ([]byte, error) {
	ch := make(chan *Event, 1)
	rt.Register(op, ch)
	var ev *Event
	select {
	case ev = <-ch:
	case <-ctx.Done():
		ev = rt.cancelAndCollect(op, ch)
	}
	if ev == nil {
		return nil, fmt.Errorf("%s: %w", what, ErrAlreadyClosed)
	}
	if ev.Kind == ASTER_EVENT_OPERATION_CANCELLED {
		rt.releaseEventBuffer(ev)
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		return nil, ErrCancelled
	}
	return expect(rt, ev, uint32(expected), what)
}

func (s *BlobCustodyScope) run(ctx context.Context, what string, expected EventKind, submit func(*C.aster_operation_t) C.int32_t) ([]byte, error) {
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	s.mu.Lock()
	if s.closed {
		s.mu.Unlock()
		return nil, ErrAlreadyClosed
	}
	rt := s.runtime.retain()
	var op C.aster_operation_t
	err := wrapCall(what, func() C.int32_t { return submit(&op) })
	s.mu.Unlock()
	defer rt.release()
	if err != nil {
		return nil, err
	}
	return awaitCustodyOp(ctx, rt, uint64(op), expected, what)
}

// Protect adds a typed root, even before fetching its bytes. HashSeq custody
// includes its graph as children become known; it imposes no Collection schema.
func (s *BlobCustodyScope) Protect(ctx context.Context, hash string, format BlobFormat) error {
	var a cArena
	defer a.free()
	_, err := s.run(ctx, "aster_blob_custody_protect", ASTER_EVENT_BLOB_CUSTODY_DONE, func(op *C.aster_operation_t) C.int32_t {
		return C.aster_blob_custody_protect(C.uint64_t(s.runtime.handle), C.uint64_t(s.handle), a.str(hash), C.uint32_t(format), 0, op)
	})
	return err
}

// AddBytes copies bytes into the store under temporary custody, with no
// automatic persistent tag. Retain commits a named root after host verification.
func (s *BlobCustodyScope) AddBytes(ctx context.Context, data []byte, format BlobFormat) (BlobID, error) {
	var a cArena
	defer a.free()
	p, err := s.run(ctx, "aster_blob_custody_add_bytes", ASTER_EVENT_BLOB_ADDED, func(op *C.aster_operation_t) C.int32_t {
		return C.aster_blob_custody_add_bytes(C.uint64_t(s.runtime.handle), C.uint64_t(s.handle), a.bytes(data), C.uint32_t(format), 0, op)
	})
	return BlobID(p), err
}

// AddPath copies a file into temporary custody; later edits cannot alter the
// imported bytes. No automatic persistent tag is created.
func (s *BlobCustodyScope) AddPath(ctx context.Context, path string, format BlobFormat) (BlobID, error) {
	var a cArena
	defer a.free()
	p, err := s.run(ctx, "aster_blob_custody_add_path", ASTER_EVENT_BLOB_ADDED, func(op *C.aster_operation_t) C.int32_t {
		return C.aster_blob_custody_add_path(C.uint64_t(s.runtime.handle), C.uint64_t(s.handle), a.str(path), C.uint32_t(format), 0, op)
	})
	return BlobID(p), err
}

// Retain commits the exact named tag and typed root, replacing that tag's prior
// root. It creates no extra automatic tag. Custody remains until scope close.
func (s *BlobCustodyScope) Retain(ctx context.Context, hash string, format BlobFormat, tagName string) error {
	var a cArena
	defer a.free()
	_, err := s.run(ctx, "aster_blob_custody_retain", ASTER_EVENT_BLOB_CUSTODY_DONE, func(op *C.aster_operation_t) C.int32_t {
		return C.aster_blob_custody_retain(C.uint64_t(s.runtime.handle), C.uint64_t(s.handle), a.str(hash), C.uint32_t(format), a.str(tagName), 0, op)
	})
	return err
}

// Read copies a local root's raw bytes while holding all scope guards. For a
// HashSeq this returns its hash sequence, without interpreting Collection data.
func (s *BlobCustodyScope) Read(ctx context.Context, hash string) ([]byte, error) {
	var a cArena
	defer a.free()
	p, err := s.run(ctx, "aster_blob_custody_read", ASTER_EVENT_BLOB_READ, func(op *C.aster_operation_t) C.int32_t {
		return C.aster_blob_custody_read(C.uint64_t(s.runtime.handle), C.uint64_t(s.handle), a.str(hash), 0, op)
	})
	return nonNil(p), err
}

// DownloadHashFrom protects the typed root before fetching from ordered
// providers. Accepted work keeps all guards if Close races the fetch. With
// toStore only the fetch report is returned, with an empty byte slice. Cancellation
// waits for downloader cleanup and can include network drain; it is not a prompt
// deadline for a stalled peer.
func (s *BlobCustodyScope) DownloadHashFrom(ctx context.Context, hash string, providers []string, format BlobFormat, strategy FetchStrategy, toStore bool) ([]byte, FetchReport, error) {
	var a cArena
	defer a.free()
	flags := fetchReportFlags(toStore)
	p, err := s.run(ctx, "aster_blob_custody_download_hash_from", ASTER_EVENT_BLOB_FETCHED, func(op *C.aster_operation_t) C.int32_t {
		return C.aster_blob_custody_download_hash_from(C.uint64_t(s.runtime.handle), C.uint64_t(s.handle), a.str(hash), a.list(providers), C.uint32_t(format), C.uint32_t(strategy), flags, 0, op)
	})
	if err != nil {
		return nil, FetchReport{}, err
	}
	report, data, err := parseFetchReport(p)
	return nonNil(data), report, err
}

// BlobFetchResult is one hash's outcome in BlobCustodyScope.DownloadMany:
// Err is nil and Report describes what each provider did, or Err is the
// reason no provider served the blob.
type BlobFetchResult struct {
	Hash   string
	Report FetchReport
	Err    error
}

// DownloadMany protects every raw hash, then fetches them to the store over
// one stream per provider attempt instead of one per blob. Providers are tried
// in order, each asked for the blobs still missing. Results are in request
// order; a hash no provider served has its own Err and the others still
// arrive. A repeated hash is fetched once. The call itself fails only when the
// fetch cannot start or the scope is closed. Blobs stay stored and protected
// until the scope closes; read them with Read. Use it for many small blobs from
// the same providers.
func (s *BlobCustodyScope) DownloadMany(ctx context.Context, hashes, providers []string) ([]BlobFetchResult, error) {
	var a cArena
	defer a.free()
	p, err := s.run(ctx, "aster_blob_custody_download_many", ASTER_EVENT_BLOB_FETCHED_BATCH, func(op *C.aster_operation_t) C.int32_t {
		return C.aster_blob_custody_download_many(C.uint64_t(s.runtime.handle), C.uint64_t(s.handle), a.list(hashes), a.list(providers), 0, op)
	})
	if err != nil {
		return nil, err
	}
	return decodeFetchedBatch(p, len(hashes))
}

// Wire: u32 count, then per entry a 32-byte hash, u8 ok, 3 zero bytes, u32
// length and that many bytes: a fetch report v2 when ok, else the message.
func decodeFetchedBatch(p []byte, expectedCount int) ([]BlobFetchResult, error) {
	bad := func(reason string) ([]BlobFetchResult, error) {
		return nil, fmt.Errorf("fetched batch: %s: %w", reason, ErrInternal)
	}
	if len(p) < 4 {
		return bad("truncated count")
	}
	count := int(binary.LittleEndian.Uint32(p))
	p = p[4:]
	if count != expectedCount {
		return bad("count does not match requested hashes")
	}
	out := make([]BlobFetchResult, 0, count)
	for i := 0; i < count; i++ {
		if len(p) < 40 {
			return bad("truncated entry header")
		}
		r := BlobFetchResult{Hash: hex.EncodeToString(p[:32])}
		ok := p[32]
		n := int(binary.LittleEndian.Uint32(p[36:40]))
		p = p[40:]
		if n < 0 || n > len(p) {
			return bad("truncated entry body")
		}
		body := p[:n]
		p = p[n:]
		switch ok {
		case 1:
			report, rest, err := parseFetchReport(body)
			if err != nil || len(rest) != 0 {
				return bad("bad fetch report")
			}
			r.Report = report
		case 0:
			r.Err = errors.New(string(body))
		default:
			return bad("invalid ok marker")
		}
		out = append(out, r)
	}
	if len(p) != 0 {
		return bad("trailing bytes")
	}
	return out, nil
}

func (b *Blobs) verified(ctx context.Context, what string, submit func(*C.aster_operation_t) C.int32_t) (BlobID, error) {
	if err := ctx.Err(); err != nil {
		return "", err
	}
	rt := b.runtime.retain()
	defer rt.release()
	var op C.aster_operation_t
	if err := wrapCall(what, func() C.int32_t { return submit(&op) }); err != nil {
		return "", err
	}
	p, err := awaitCustodyOp(ctx, rt, uint64(op), ASTER_EVENT_BLOB_ADDED, what)
	return BlobID(p), err
}

// AddBytesVerified imports copied bytes under continuous temporary custody,
// verifies their store-computed hash, then commits exactly tagName on a match.
// A mismatch preserves the old tag; no automatic root is created. Cancellation
// waits for cleanup, or returns actual success/error if tag commit already began.
func (b *Blobs) AddBytesVerified(ctx context.Context, data []byte, expectedHash string, format BlobFormat, tagName string) (BlobID, error) {
	var a cArena
	defer a.free()
	return b.verified(ctx, "aster_blobs_add_bytes_verified", func(op *C.aster_operation_t) C.int32_t {
		return C.aster_blobs_add_bytes_verified(C.uint64_t(b.runtime.handle), C.uint64_t(b.node.handle), a.bytes(data), a.str(expectedHash), C.uint32_t(format), a.str(tagName), 0, op)
	})
}

// AddPathVerified copies a file, verifies its store-computed hash and commits
// exactly tagName on a match. Ownership and cancellation follow AddBytesVerified.
func (b *Blobs) AddPathVerified(ctx context.Context, path, expectedHash string, format BlobFormat, tagName string) (BlobID, error) {
	var a cArena
	defer a.free()
	return b.verified(ctx, "aster_blobs_add_path_verified", func(op *C.aster_operation_t) C.int32_t {
		return C.aster_blobs_add_path_verified(C.uint64_t(b.runtime.handle), C.uint64_t(b.node.handle), a.str(path), a.str(expectedHash), C.uint32_t(format), a.str(tagName), 0, op)
	})
}
