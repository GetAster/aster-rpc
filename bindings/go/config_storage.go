//go:build cgo

package aster

/*
#include <stdint.h>
#include <string.h>

#include "aster_ffi.h"
*/
import "C"

import "fmt"

// setStorageNative copies the [storage] page-cache bounds into n's library
// storage (aster_config_set_storage, C ABI 9.9). The caller releases n. A set
// bound of 0 is passed through: the node refuses to start on it.
func (c *AsterConfig) setStorageNative(n *C.aster_config_t) error {
	if c.DocsCacheBytes == nil && c.BlobsCacheBytes == nil {
		return nil
	}
	var s C.aster_storage_config_t
	s.struct_size = C.uint32_t(C.sizeof_aster_storage_config_t)
	if c.DocsCacheBytes != nil {
		s.set |= C.ASTER_STORAGE_DOCS_CACHE_BYTES
		s.docs_cache_bytes = C.uint64_t(*c.DocsCacheBytes)
	}
	if c.BlobsCacheBytes != nil {
		s.set |= C.ASTER_STORAGE_BLOBS_CACHE_BYTES
		s.blobs_cache_bytes = C.uint64_t(*c.BlobsCacheBytes)
	}
	if err := ffiStatus(func() C.int32_t { return C.aster_config_set_storage(n, &s) }); err != nil {
		return fmt.Errorf("aster_config_set_storage: %w", err)
	}
	return nil
}

// storageFromNative reads the [storage] cache bounds of n (aster_config_storage).
func (c *AsterConfig) storageFromNative(n *C.aster_config_t) {
	c.DocsCacheBytes, c.BlobsCacheBytes = nil, nil
	var s C.aster_storage_config_t
	s.struct_size = C.uint32_t(C.sizeof_aster_storage_config_t)
	if C.aster_config_storage(n, &s) != C.ASTER_STATUS_OK {
		return
	}
	if s.set&C.ASTER_STORAGE_DOCS_CACHE_BYTES != 0 {
		v := uint64(s.docs_cache_bytes)
		c.DocsCacheBytes = &v
	}
	if s.set&C.ASTER_STORAGE_BLOBS_CACHE_BYTES != 0 {
		v := uint64(s.blobs_cache_bytes)
		c.BlobsCacheBytes = &v
	}
}
