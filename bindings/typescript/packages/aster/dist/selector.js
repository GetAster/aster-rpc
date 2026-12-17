/**
 * Typed selector terms for `[connect]` peer selection (Rust
 * `aster::select::Selector`). A selector is the text a call's `select`
 * option or a target's `selector` takes; terms are comma-separated and ANDed.
 */
const LITERAL = /^[A-Za-z0-9._-]+$/;
/** @group Server and Client */
export const Selector = {
    /**
     * `holder=<prefix><value>`: route the call to the node holding the lease
     * on resource `prefix + value` (Rust `Selector::holder`). The target needs
     * `holder_via` in `[connect]`. `value` is a request literal: 1–63 bytes of
     * `A-Z a-z 0-9 . _ -`, not `.` or `..`; anything else throws.
     */
    holder(prefix, value) {
        if (value.length > 63 || !LITERAL.test(value) || value === '.' || value === '..') {
            throw new RangeError(`invalid holder value ${JSON.stringify(value)}`);
        }
        return `holder=${prefix}${value}`;
    },
};
//# sourceMappingURL=selector.js.map