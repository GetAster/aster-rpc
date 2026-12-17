/**
 * Service metadata types and registry.
 *
 * These types describe the structure of an Aster RPC service at runtime.
 * They are populated by the decorators in decorators.ts.
 */
/** Attribute key used to store ServiceInfo on decorated classes. */
export const SERVICE_INFO_KEY = Symbol.for('aster.service_info');
/** Attribute key used to store MethodInfo on decorated methods. */
export const METHOD_INFO_KEY = Symbol.for('aster.method_info');
/** Get ServiceInfo from a decorated class or instance. */
export function getServiceInfo(target) {
    if (target === null || target === undefined)
        return undefined;
    // Check on the class itself
    const info = target[SERVICE_INFO_KEY];
    if (info)
        return info;
    // Check on the constructor (if target is an instance)
    const ctor = target.constructor;
    if (ctor)
        return ctor[SERVICE_INFO_KEY];
    return undefined;
}
/**
 * Registry for looking up registered services and dispatching RPC calls.
 */
export class ServiceRegistry {
    _services = new Map(); // key: "name/version"
    _servicesByName = new Map(); // key: name (latest)
    /** Register a service instance. */
    register(serviceInstance) {
        const info = getServiceInfo(serviceInstance);
        if (!info) {
            throw new TypeError(`${serviceInstance.constructor.name} is not decorated with @Service. ` +
                `Use @Service({ name: ..., version: ... }) before registering.`);
        }
        const key = `${info.name}/${info.version}`;
        if (this._services.has(key)) {
            throw new Error(`Service ${info.name} v${info.version} is already registered.`);
        }
        // Attach the instance
        info.instance = serviceInstance;
        this._services.set(key, info);
        this._servicesByName.set(info.name, info);
        return info;
    }
    /** Look up a service by name and optional version. */
    lookup(serviceName, version) {
        if (version !== undefined) {
            return this._services.get(`${serviceName}/${version}`);
        }
        return this._servicesByName.get(serviceName);
    }
    /** Look up a specific method in a service. */
    lookupMethod(serviceName, methodName, version) {
        const svc = this.lookup(serviceName, version);
        if (!svc)
            return undefined;
        const method = svc.methods.get(methodName);
        if (!method)
            return undefined;
        return [svc, method];
    }
    /** All registered services. */
    services() {
        return this._services.values();
    }
    /** Number of registered services. */
    get size() {
        return this._services.size;
    }
    /** Get all registered services as an array. */
    getAllServices() {
        return [...this._services.values()];
    }
}
/** Look up a method on a service info object. */
export function getMethod(serviceInfo, methodName) {
    return serviceInfo.methods.get(methodName);
}
/** Check if a service has a method. */
export function hasMethod(serviceInfo, methodName) {
    return serviceInfo.methods.has(methodName);
}
// ── Default registry singleton ────────────────────────────────────────────────
let _defaultRegistry;
/** Get the process-wide default registry (creates one if not set). */
export function getDefaultRegistry() {
    if (!_defaultRegistry)
        _defaultRegistry = new ServiceRegistry();
    return _defaultRegistry;
}
/** Set the process-wide default registry. */
export function setDefaultRegistry(registry) {
    _defaultRegistry = registry;
}
//# sourceMappingURL=service.js.map