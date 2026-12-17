/**
 * Registry ACL — access control list for registry doc entries.
 *
 * Mirrors bindings/python/aster/registry/acl.py.
 *
 * Starts in open mode (all authors trusted). When the first ACL
 * entry is set, switches to restricted mode.
 */
import { aclKey } from './keys.js';
/**
 * Registry ACL — filters doc entries by trusted authors.
 */
export class RegistryACL {
    writers = new Set();
    readers = new Set();
    admins = new Set();
    _restricted = false;
    /** Whether ACL is in restricted mode. */
    get restricted() {
        return this._restricted;
    }
    /** Check if an author is a trusted writer. */
    isTrustedWriter(authorId) {
        if (!this._restricted)
            return true;
        return this.writers.has(authorId) || this.admins.has(authorId);
    }
    /** Check if an author is a trusted reader. */
    isTrustedReader(authorId) {
        if (!this._restricted)
            return true;
        return this.readers.has(authorId) || this.writers.has(authorId) || this.admins.has(authorId);
    }
    /**
     * Filter entries to only those from trusted authors.
     *
     * @param entries - Array of [authorId, value] pairs
     * @returns Filtered entries
     */
    filterTrusted(entries) {
        if (!this._restricted)
            return entries;
        return entries.filter(e => this.isTrustedWriter(e.authorId));
    }
    /** Add a writer and switch to restricted mode. */
    async addWriter(authorId, doc, adminAuthorId) {
        this.writers.add(authorId);
        this._restricted = true;
        if (doc && adminAuthorId) {
            const encoder = new TextEncoder();
            const data = JSON.stringify([...this.writers]);
            await doc.setBytes(adminAuthorId, aclKey('writers'), encoder.encode(data));
        }
    }
    /** Add a reader. */
    addReader(authorId) {
        this.readers.add(authorId);
        this._restricted = true;
    }
    /** Add an admin. */
    addAdmin(authorId) {
        this.admins.add(authorId);
        this._restricted = true;
    }
    /** Remove a writer from the ACL. */
    removeWriter(authorId) {
        this.writers.delete(authorId);
    }
    /** Get all writers. */
    getWriters() {
        return [...this.writers];
    }
    /** Get all readers. */
    getReaders() {
        return [...this.readers];
    }
    /** Get all admins. */
    getAdmins() {
        return [...this.admins];
    }
    /**
     * Reload ACL state from the registry doc.
     */
    async reload(doc, authorId) {
        const decoder = new TextDecoder();
        const writersData = await doc.getExact(authorId, aclKey('writers'));
        if (writersData) {
            const list = JSON.parse(decoder.decode(writersData));
            this.writers = new Set(list);
            this._restricted = true;
        }
        const readersData = await doc.getExact(authorId, aclKey('readers'));
        if (readersData) {
            const list = JSON.parse(decoder.decode(readersData));
            this.readers = new Set(list);
        }
        const adminsData = await doc.getExact(authorId, aclKey('admins'));
        if (adminsData) {
            const list = JSON.parse(decoder.decode(adminsData));
            this.admins = new Set(list);
        }
    }
}
//# sourceMappingURL=acl.js.map