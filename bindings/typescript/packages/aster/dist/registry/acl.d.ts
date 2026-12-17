/**
 * Registry ACL — access control list for registry doc entries.
 *
 * Mirrors bindings/python/aster/registry/acl.py.
 *
 * Starts in open mode (all authors trusted). When the first ACL
 * entry is set, switches to restricted mode.
 */
/** Doc handle interface for ACL operations. */
interface AclDoc {
    setBytes(authorHex: string, key: string, value: Uint8Array): Promise<string>;
    getExact(authorHex: string, key: string): Promise<Uint8Array | null>;
}
/**
 * Registry ACL — filters doc entries by trusted authors.
 */
export declare class RegistryACL {
    private writers;
    private readers;
    private admins;
    private _restricted;
    /** Whether ACL is in restricted mode. */
    get restricted(): boolean;
    /** Check if an author is a trusted writer. */
    isTrustedWriter(authorId: string): boolean;
    /** Check if an author is a trusted reader. */
    isTrustedReader(authorId: string): boolean;
    /**
     * Filter entries to only those from trusted authors.
     *
     * @param entries - Array of [authorId, value] pairs
     * @returns Filtered entries
     */
    filterTrusted<T extends {
        authorId: string;
    }>(entries: T[]): T[];
    /** Add a writer and switch to restricted mode. */
    addWriter(authorId: string, doc?: AclDoc, adminAuthorId?: string): Promise<void>;
    /** Add a reader. */
    addReader(authorId: string): void;
    /** Add an admin. */
    addAdmin(authorId: string): void;
    /** Remove a writer from the ACL. */
    removeWriter(authorId: string): void;
    /** Get all writers. */
    getWriters(): string[];
    /** Get all readers. */
    getReaders(): string[];
    /** Get all admins. */
    getAdmins(): string[];
    /**
     * Reload ACL state from the registry doc.
     */
    reload(doc: AclDoc, authorId: string): Promise<void>;
}
export {};
//# sourceMappingURL=acl.d.ts.map