//go:build cgo

package aster

import "fmt"

// SelectorHolder is the selector term holder=<prefix><value> (Rust
// Selector::holder): route a call to the node holding the lease on that
// resource, resolved through the target's HolderVia. Pass it to WithSelector
// or a target's Selector. value must be 1-63 bytes of [A-Za-z0-9._-] and not
// "." or ".."; prefix is the application's resource prefix (e.g. "cart/").
//
//	sel, err := aster.SelectorHolder("cart/", userID)
//	reply, err := aster.Call[Req, Resp](ctx, rc, "Cart", "add", &req, aster.WithSelector(sel))
func SelectorHolder(prefix, value string) (string, error) {
	if !selectorLiteral(value, 63) {
		return "", fmt.Errorf("selector: invalid holder value %q: %w", value, ErrInvalidArgument)
	}
	return "holder=" + prefix + value, nil
}

// selectorLiteral mirrors Rust select::request_literal.
func selectorLiteral(v string, max int) bool {
	if v == "" || len(v) > max || v == "." || v == ".." {
		return false
	}
	for i := 0; i < len(v); i++ {
		b := v[i]
		if !(b >= 'a' && b <= 'z' || b >= 'A' && b <= 'Z' || b >= '0' && b <= '9' || b == '.' || b == '_' || b == '-') {
			return false
		}
	}
	return true
}
