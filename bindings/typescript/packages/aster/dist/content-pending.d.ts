import type { ContentProgress } from '@aster-rpc/transport';
import type { NativeAddon } from './native.js';
/** An entry exists, but its content is not yet complete locally. */
export declare class ContentPending extends Error {
    readonly code = "ContentPending";
    readonly hash: string;
    readonly contentLen: number;
    readonly bytesLocal: number;
    readonly status: Exclude<ContentProgress['status'], 'complete'>;
    constructor(progress: Omit<ContentProgress, 'status'> & {
        status: ContentPending['status'];
    });
}
/** Restore the structured Rust error across NAPI's Error transport. */
export declare function installContentPending(addon: NativeAddon): void;
//# sourceMappingURL=content-pending.d.ts.map