/**
 * Types and registration glue for files emitted by `aster-gen`.
 *
 * `aster-gen` scans a TypeScript project at build time and emits a
 * single `aster-rpc.generated.ts` file exporting `SERVICES` and `WIRE_TYPES`
 * literals that describe every `@Service` and `@WireType` class found.
 * The runtime decorators are pure markers — all the metadata lives in
 * the generated file.
 *
 * The generated file is auto-imported by `AsterServer.start()`:
 *
 * ```ts
 * // Run `npx aster-gen` first — emits aster-rpc.generated.ts
 * const server = new AsterServer({
 *   services: [new MissionControlService()],
 * });
 * await server.start();  // auto-imports aster-rpc.generated.js
 * ```
 *
 * Under the hood, `start()` calls {@link registerGenerated} which
 * stamps the generated metadata onto each class constructor under the
 * existing `SERVICE_INFO_KEY` / `WIRE_TYPE_KEY` symbols, so the runtime
 * path (`ServiceRegistry.register`, the JSON shape validator, Fory type
 * registration) keeps working unchanged.
 */
import { SERVICE_INFO_KEY, } from './service.js';
import { WIRE_TYPE_KEY } from './decorators.js';
import { registerScalarPlan, scalarLeafFor } from './scalars.js';
function shapeLeaf(f) {
    if (f.kind === 'primitive')
        return scalarLeafFor(f.wire);
    if (f.kind === 'ref')
        return { kind: 'ref', tag: f.refTag };
    return { kind: 'none' };
}
/** The codec's uuid / ulid / date / decimal conversion plan for one generated wire type. */
function scalarPlanFromShape(fields) {
    return fields.map((f) => {
        switch (f.kind) {
            case 'list':
            case 'set':
                return { name: f.name, container: f.kind, value: shapeLeaf(f.element) };
            case 'map':
                return { name: f.name, container: 'map', key: shapeLeaf(f.key), value: shapeLeaf(f.value) };
            default:
                return { name: f.name, container: 'none', value: shapeLeaf(f) };
        }
    });
}
/**
 * Registry of generated method-level field info keyed by `{serviceName, version, methodName}`.
 *
 * Consumed by `runtime.ts:_buildManifest` in preference to the
 * runtime `extractFields` reflection path. Populated by
 * {@link registerGenerated}.
 */
const _methodFieldsRegistry = new Map();
function methodFieldsKey(service, version, method) {
    return `${service}/${version}/${method}`;
}
/** Look up pre-derived manifest fields for a method. Returns `undefined` if the project was not generated. */
export function getGeneratedMethodFields(service, version, method) {
    return _methodFieldsRegistry.get(methodFieldsKey(service, version, method));
}
/**
 * Registry of `WireTypeShape` entries keyed by class constructor.
 *
 * The JSON shape validator in `codec.ts` consults this to look up the
 * pre-built field set / nested type map without instantiating the
 * class. Populated by {@link registerGenerated}.
 */
const _wireShapeRegistry = new WeakMap();
/** Look up the pre-built shape for a `@WireType` class. */
export function getWireShape(cls) {
    return _wireShapeRegistry.get(cls);
}
/**
 * Wire the generated file into the runtime.
 *
 * Normally you don't call this directly — `AsterServer.start()`
 * auto-imports `aster-rpc.generated.js` and calls this for you.
 *
 * If called directly, call once before constructing `AsterServer`. It:
 *
 * 1. Stamps `WIRE_TYPE_KEY` onto every wire type class constructor
 *    and records its pre-built shape in the shape registry so the
 *    JSON validator doesn't `new cls()` at decode time.
 * 2. If a codec is provided, registers every wire type with Fory in
 *    dependency order.
 * 3. For every service, builds a `ServiceInfo` (the same shape the
 *    old `@Service` decorator used to produce), attaches handler
 *    references from the class prototype, and stamps it onto the
 *    class constructor under `SERVICE_INFO_KEY`. The existing
 *    `ServiceRegistry.register(instance)` path then finds it
 *    unchanged.
 *
 * Calling this more than once is safe — later calls overwrite any
 * previous registration for the same class.
 */
export function registerGenerated(opts) {
    // Phase 1: wire types — shape registry + WIRE_TYPE_KEY + optional Fory.
    for (const shape of opts.WIRE_TYPES) {
        shape.ctor[WIRE_TYPE_KEY] = shape.tag;
        _wireShapeRegistry.set(shape.ctor, shape);
        registerScalarPlan(shape.tag, scalarPlanFromShape(shape.fields));
    }
    // New path (aster-gen v2): BUILD_ALL_TYPES uses Type.struct() to build
    // and register all Fory type structs in one pass. Replaces the legacy
    // foryTypeInfo path which required a user-supplied callback.
    if (opts.buildAllTypes && opts.fory && opts.Type && opts.codec) {
        opts.buildAllTypes(opts.fory, opts.Type, opts.codec);
    }
    // Phase 2: services — build ServiceInfo per class and stamp it on
    // the constructor under SERVICE_INFO_KEY, matching the legacy
    // decoration output so `getServiceInfo` / `ServiceRegistry.register`
    // keep working. Also stash the pre-derived manifest field info so
    // `runtime.ts:_buildManifest` can skip its runtime `new Ctor()` path.
    for (const svc of opts.SERVICES) {
        const proto = svc.ctor.prototype;
        const methods = new Map();
        // `aster-gen` evaluates `requires` statically (a role, a constant such
        // as `Role.STATUS`, `anyOf(...)` / `allOf(...)`); files generated by
        // older versions carry `undefined`. Fall back to what the decorators
        // recorded on the class: dropping it would silently open every gated
        // method.
        const decorated = svc.ctor[SERVICE_INFO_KEY];
        for (const m of svc.methods) {
            const handler = proto[m.name];
            if (typeof handler !== 'function') {
                throw new Error(`registerGenerated: ${svc.ctor.name}.${m.name} is not a function. ` +
                    `The generated file references a method that no longer exists on the class — ` +
                    `regenerate with: bunx aster-gen`);
            }
            methods.set(m.name, {
                name: m.name,
                pattern: m.pattern,
                requestType: m.requestType,
                responseType: m.responseType,
                timeout: m.timeout,
                idempotent: m.idempotent,
                serialization: m.serialization,
                requires: m.requires ?? decorated?.methods.get(m.name)?.requires,
                handler,
                metadata: m.metadata,
                acceptsCtx: m.acceptsCtx,
                requestTypeHash: m.requestTypeHash,
                responseTypeHash: m.responseTypeHash,
            });
            _methodFieldsRegistry.set(methodFieldsKey(svc.name, svc.version, m.name), { requestFields: m.requestFields, responseFields: m.responseFields });
        }
        const info = {
            name: svc.name,
            version: svc.version,
            scoped: svc.scoped,
            methods,
            serializationModes: [...svc.serializationModes],
            requires: svc.requires ?? decorated?.requires,
            metadata: svc.metadata,
            instance: undefined,
        };
        svc.ctor[SERVICE_INFO_KEY] = info;
    }
}
//# sourceMappingURL=generated.js.map