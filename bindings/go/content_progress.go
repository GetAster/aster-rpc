package aster

import (
	"context"
	"encoding/binary"
	"encoding/hex"
	"errors"
	"fmt"
	"time"
)

// DownloadStatus is the docs engine's state for a content hash.
type DownloadStatus string

const (
	DownloadComplete    DownloadStatus = "complete"
	DownloadQueued      DownloadStatus = "queued"
	DownloadDownloading DownloadStatus = "downloading"
	DownloadNoProvider  DownloadStatus = "no_provider"
)

// ContentProgress reports locally present bytes and the engine's download state.
type ContentProgress struct {
	Hash       string
	ContentLen uint64
	BytesLocal uint64
	Status     DownloadStatus
}

// ErrContentPending distinguishes synced metadata with unavailable content from a missing entry.
var ErrContentPending = errors.New("document content pending")

// ContentPendingError is returned by GetExact when metadata has synced before content.
// Use errors.As to inspect the progress fields, or errors.Is with ErrContentPending.
type ContentPendingError struct{ ContentProgress }

func (e *ContentPendingError) Error() string {
	return fmt.Sprintf("document content pending: %s (%d/%d bytes, %s)", e.Hash, e.BytesLocal, e.ContentLen, e.Status)
}
func (e *ContentPendingError) Unwrap() error { return ErrContentPending }

func parseContentProgress(p []byte) (ContentProgress, error) {
	if len(p) != 52 || p[0] != 1 || p[1] > 3 || p[2] != 0 || p[3] != 0 {
		return ContentProgress{}, fmt.Errorf("document content progress: invalid payload")
	}
	statuses := [...]DownloadStatus{DownloadComplete, DownloadQueued, DownloadDownloading, DownloadNoProvider}
	return ContentProgress{Hash: hex.EncodeToString(p[4:36]), ContentLen: binary.LittleEndian.Uint64(p[36:44]), BytesLocal: binary.LittleEndian.Uint64(p[44:52]), Status: statuses[p[1]]}, nil
}

func watchContent(ctx context.Context, read func(context.Context) (ContentProgress, error)) (<-chan ContentProgress, <-chan error) {
	out := make(chan ContentProgress)
	errs := make(chan error, 1)
	go func() {
		defer close(out)
		defer close(errs)
		var previous ContentProgress
		first := true
		for {
			if ctx.Err() != nil {
				return
			}
			progress, err := read(ctx)
			if ctx.Err() != nil {
				return
			}
			if err != nil {
				errs <- err
				return
			}
			if first || progress != previous {
				select {
				case out <- progress:
				case <-ctx.Done():
					return
				}
				first = false
				previous = progress
			}
			if progress.Status == DownloadComplete || progress.Status == DownloadNoProvider {
				return
			}
			timer := time.NewTimer(100 * time.Millisecond)
			select {
			case <-ctx.Done():
				timer.Stop()
				return
			case <-timer.C:
			}
		}
	}()
	return out, errs
}
