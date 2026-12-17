/**
 * Service metadata types and registry.
 *
 * These types describe the structure of an Aster RPC service at runtime.
 * They are populated by the decorators in decorators.ts.
 */
import type { RpcPattern, SerializationMode } from './types.js';
import type { Metadata } from './metadata.js';
/** Capability requirement for method-level access control. */
export interface CapabilityRequirement {
    kind: 'role' | 'any_of' | 'all_of';
    roles: string[];
}
/** Method metadata describing a single RPC method. */
export interface MethodInfo {
    name: string;
    pattern: RpcPattern;
    requestType: unknown;
    responseType: unknown;
    timeout: number | undefined;
    idempotent: boolean;
    serialization: SerializationMode | undefined;
    requires: CapabilityRequirement | undefined;
    handler: ((...args: any[]) => any) | undefined;
    metadata: Metadata | undefined;
    /** Per-call response buffer limit for this method, bytes (1..=128 MiB). */
    responseBufferBytes?: number;
    /**
     * True if the handler declares a second parameter (interpreted as a
     * CallContext injection). Detected at @Service decoration time via
     * ``handler.length``.
     */
    acceptsCtx?: boolean;
    /**
     * 32-byte BLAKE3 hash of the canonical request TypeDef, computed at
     * build time by aster-gen. Present when the service was registered
     * via {@link registerGenerated}; absent on the pure-decorator path.
     * When absent, contract identity falls back to a zero hash — the
     * resulting contract_id is stable per-service but not equivalent to
     * what Python/Java compute for the same logical service.
     */
    requestTypeHash?: Uint8Array;
    /** Counterpart to {@link requestTypeHash}. */
    responseTypeHash?: Uint8Array;
}
/** Service metadata describing an RPC service. */
export interface ServiceInfo {
    name: string;
    version: number;
    scoped: 'shared' | 'session';
    methods: Map<string, MethodInfo>;
    serializationModes: SerializationMode[];
    requires: CapabilityRequirement | undefined;
    metadata: Metadata | undefined;
    /** The actual service instance (set when registered with a Server). */
    instance: unknown;
}
/** Attribute key used to store ServiceInfo on decorated classes. */
export declare const SERVICE_INFO_KEY: unique symbol;
/** Attribute key used to store MethodInfo on decorated methods. */
export declare const METHOD_INFO_KEY: unique symbol;
/** Get ServiceInfo from a decorated class or instance. */
export declare function getServiceInfo(target: unknown): ServiceInfo | undefined;
/**
 * Registry for looking up registered services and dispatching RPC calls.
 */
export declare class ServiceRegistry {
    private _services;
    private _servicesByName;
    /** Register a service instance. */
    register(serviceInstance: object): ServiceInfo;
    /** Look up a service by name and optional version. */
    lookup(serviceName: string, version?: number): ServiceInfo | undefined;
    /** Look up a specific method in a service. */
    lookupMethod(serviceName: string, methodName: string, version?: number): [ServiceInfo, MethodInfo] | undefined;
    /** All registered services. */
    services(): IterableIterator<ServiceInfo>;
    /** Number of registered services. */
    get size(): number;
    /** Get all registered services as an array. */
    getAllServices(): ServiceInfo[];
}
/** Look up a method on a service info object. */
export declare function getMethod(serviceInfo: ServiceInfo, methodName: string): MethodInfo | undefined;
/** Check if a service has a method. */
export declare function hasMethod(serviceInfo: ServiceInfo, methodName: string): boolean;
/** Get the process-wide default registry (creates one if not set). */
export declare function getDefaultRegistry(): ServiceRegistry;
/** Set the process-wide default registry. */
export declare function setDefaultRegistry(registry: ServiceRegistry): void;
//# sourceMappingURL=service.d.ts.map