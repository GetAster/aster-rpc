/**
 * DynamicTypeFactory — synthesize wire-compatible types from contract manifests.
 *
 * Enables calling remote services without local type definitions.
 * Given a ContractManifest, this factory creates JavaScript classes
 * with the correct field names and Fory wire tags.
 *
 * Used by the shell, MCP server, and dynamic clients.
 */
import { WIRE_TYPE_KEY } from './decorators.js';
import { ContainerKind, TypeKind, } from './contract/identity.js';
import { foryTypeFor } from './wire-types.js';
import { Decimal, registerScalarPlan, scalarLeafFor, } from './scalars.js';
/**
 * Create a dynamic type class from a wire tag and field descriptors.
 *
 * The returned class:
 * - Has the correct wire tag (set via WIRE_TYPE_KEY symbol)
 * - Accepts a partial init object in the constructor
 * - Has default values for all fields based on their type
 */
export function createDynamicType(wireTag, fields) {
    // Build default values
    const defaults = {};
    for (const field of fields) {
        defaults[field.name] = field.default ?? defaultForField(field);
    }
    // Create the class dynamically
    const DynClass = class {
        static wireTag = wireTag;
        constructor(init) {
            // Apply defaults
            for (const [key, value] of Object.entries(defaults)) {
                this[key] = value;
            }
            // Apply init overrides
            if (init) {
                for (const [key, value] of Object.entries(init)) {
                    this[key] = value;
                }
            }
        }
    };
    // Set wire type tag
    DynClass[WIRE_TYPE_KEY] = wireTag;
    // Set the class name for debugging
    Object.defineProperty(DynClass, 'name', { value: wireTag.split('/').pop() ?? wireTag });
    return DynClass;
}
/**
 * Split a wire tag into (namespace, typeName) for Fory Type.struct options.
 * Accepts both "/" and "." separators; the last segment is the type name.
 */
function splitWireTag(tag) {
    const slash = tag.lastIndexOf('/');
    if (slash >= 0)
        return { namespace: tag.slice(0, slash), typeName: tag.slice(slash + 1) };
    const dot = tag.lastIndexOf('.');
    if (dot >= 0)
        return { namespace: tag.slice(0, dot), typeName: tag.slice(dot + 1) };
    return { namespace: '', typeName: tag };
}
/** Map a v1-schema manifest field dict to a Fory Type node.
 *
 * v1 fields have a `kind` ("string" | "int" | "float" | "bool" | "bytes" |
 * "list" | "map" | "ref" | "enum") with matching *_kind siblings for
 * containers. Legacy fields only have `type: "str"`-style strings;
 * fall back to `foryFieldTypeFromString` for those.
 */
function foryFieldTypeFromField(f, Type) {
    const kind = f.kind;
    if (typeof kind !== 'string') {
        return foryFieldTypeFromString(f.type ?? 'string', Type);
    }
    switch (kind) {
        case 'string':
            return Type.string();
        case 'int':
            return Type.int32();
        case 'float':
            return Type.float64();
        case 'bool':
            return Type.bool();
        case 'bytes':
            return Type.binary();
        case 'enum':
            return Type.string();
        case 'list': {
            const itemKind = f.item_kind ?? 'string';
            const itemType = foryFieldTypeFromString(itemKind, Type);
            return Type.list(itemType);
        }
        case 'map': {
            const keyKind = f.key_kind ?? 'string';
            const valKind = f.value_kind ?? 'string';
            return Type.map(foryFieldTypeFromString(keyKind, Type), foryFieldTypeFromString(valKind, Type));
        }
        case 'ref':
            // Best-effort: unknown struct; fall through to the string default so
            // decoding doesn't crash on unregistered inner types. Server-side
            // xlang will still reject mismatches via the Fory hash check, so the
            // call surfaces a clear error rather than a silent mis-decode.
            return Type.string();
        default:
            return Type.string();
    }
}
/** Map a manifest field type string to a Fory Type node (legacy + inner-kind). */
function foryFieldTypeFromString(typeStr, Type) {
    const lower = (typeStr || 'string').toLowerCase();
    if (lower.startsWith('list[') || lower.startsWith('array[')) {
        const inner = typeStr.slice(typeStr.indexOf('[') + 1, typeStr.lastIndexOf(']'));
        return Type.list(foryFieldTypeFromString(inner, Type));
    }
    if (lower.startsWith('optional[') || lower.startsWith('nullable[')) {
        const inner = typeStr.slice(typeStr.indexOf('[') + 1, typeStr.lastIndexOf(']'));
        return foryFieldTypeFromString(inner, Type);
    }
    if (lower.startsWith('dict[') || lower.startsWith('map[')) {
        // Keys default to string in both Python and TS manifest flows.
        const body = typeStr.slice(typeStr.indexOf('[') + 1, typeStr.lastIndexOf(']'));
        const comma = body.indexOf(',');
        const valType = comma >= 0 ? body.slice(comma + 1).trim() : 'str';
        return Type.map(Type.string(), foryFieldTypeFromString(valType, Type));
    }
    switch (lower) {
        case 'str':
        case 'string':
            return Type.string();
        case 'int':
        case 'int32':
            return Type.int32();
        case 'int64':
            return Type.int64();
        case 'int16':
            return Type.int16();
        case 'int8':
            return Type.int8();
        case 'float':
        case 'float64':
        case 'double':
            return Type.float64();
        case 'float32':
            return Type.float32();
        case 'bool':
        case 'boolean':
            return Type.bool();
        case 'bytes':
        case 'binary':
            return Type.binary();
        default:
            // Unknown scalar: default to string so decoding still surfaces the value.
            return Type.string();
    }
}
/**
 * Factory that synthesizes types for all methods in a manifest.
 *
 * Returns a map of wire tag -> DynamicType for both request and response types.
 */
export class DynamicTypeFactory {
    types = new Map();
    /** Wire tags that have been registered with a Fory instance via registerWithFory. */
    foryRegistered = new Set();
    /**
     * Synthesize types for a method's request and response.
     * Returns [RequestType, ResponseType] or undefined if wire tags are missing.
     */
    synthesizeForMethod(method) {
        if (!method.requestWireTag || !method.responseWireTag)
            return undefined;
        const reqType = this.getOrCreate(method.requestWireTag, method.fields);
        const respType = this.getOrCreate(method.responseWireTag, method.responseFields ?? []);
        return [reqType, respType];
    }
    /**
     * Synthesize classes for each method's request/response types, build a
     * Fory `Type.struct` per wire tag, and register with the provided codec
     * so that `codec.encode(instance)` produces Fory bytes rather than JSON.
     *
     * Mirrors Python's `DynamicTypeFactory.register_from_manifest` followed
     * by `ForyCodec(types=factory.get_all_types())`, but for TS's register-
     * by-name Fory API.
     *
     * Idempotent per (factory, wire-tag) — calling twice with the same tag
     * is a no-op after the first call.
     */
    registerWithFory(methods, _fory, Type, codec) {
        for (const m of methods) {
            if (m.requestWireTag) {
                this.registerOne(m.requestWireTag, m.fields ?? [], Type, codec);
            }
            if (m.responseWireTag) {
                this.registerOne(m.responseWireTag, m.responseFields ?? [], Type, codec);
            }
        }
    }
    registerOne(wireTag, fields, Type, codec) {
        if (this.foryRegistered.has(wireTag))
            return;
        const cls = this.getOrCreate(wireTag, fields);
        const foryFields = {};
        for (const f of fields) {
            foryFields[f.name] = foryFieldTypeFromField(f, Type);
        }
        const { namespace, typeName } = splitWireTag(wireTag);
        const typeStruct = Type.struct({ namespace, typeName }, foryFields, { withConstructor: true });
        // Link the Fory typeInfo to the synthesized class so Fory can look up
        // the type from an instance's constructor at serialize time.
        typeStruct.initMeta(cls);
        codec.registerType(typeStruct);
        this.foryRegistered.add(wireTag);
    }
    /** Get a previously synthesized type by wire tag. */
    get(wireTag) {
        return this.types.get(wireTag);
    }
    /** Get a type by wire tag (alias for get()). */
    getType(wireTag) {
        return this.types.get(wireTag);
    }
    /** Return all synthesized types. */
    getAllTypes() {
        return [...this.types.values()];
    }
    /** Number of registered types. */
    get typeCount() {
        return this.types.size;
    }
    /**
     * Register types from a manifest's method descriptors.
     * Synthesizes request and response types for all methods.
     */
    registerFromManifest(manifest) {
        for (const method of manifest.methods) {
            this.synthesizeForMethod(method);
        }
    }
    /**
     * Build a request object for a method using default values.
     * Returns an instance of the synthesized request type.
     */
    buildRequest(method, overrides) {
        if (!method.requestWireTag)
            return overrides ?? {};
        let type = this.types.get(method.requestWireTag);
        if (!type && method.fields) {
            type = createDynamicType(method.requestWireTag, method.fields);
            this.types.set(method.requestWireTag, type);
        }
        if (!type)
            return overrides ?? {};
        const instance = new type(overrides);
        return instance;
    }
    /** All synthesized types. */
    allTypes() {
        return this.types.entries();
    }
    getOrCreate(wireTag, fields) {
        let type = this.types.get(wireTag);
        if (!type) {
            type = createDynamicType(wireTag, fields);
            this.types.set(wireTag, type);
        }
        return type;
    }
    /**
     * Register Fory types by walking the canonical TypeDef graph. This is
     * the high-fidelity path used when the client has fetched the full
     * contract collection (`types/{hash}.bin` blobs) and decoded them via
     * `decodeTypeDefBytes`. Unlike `registerWithFory`, this walks
     * transitively — nested user types in `REF` fields are resolved via
     * the typeDef graph and registered recursively.
     *
     * @param rootWireTags wire tags to start the walk from (method
     *   request/response types).
     * @param typeDefs two lookup views of the same set of TypeDefs: by
     *   `{package}/{name}` tag, and by hex BLAKE3 hash. Callers build both
     *   once per contract and pass them in.
     * @returns the set of wire tags that were resolved via the typeDef
     *   graph. Callers can diff against `rootWireTags` to decide whether
     *   to fall back to the flat manifest path for unresolved roots.
     */
    registerFromTypeDefs(rootWireTags, typeDefs, Type, codec) {
        const resolved = new Set();
        const ordered = topoSortReachable(rootWireTags, typeDefs);
        // typesByTag carries the in-progress Fory struct typeInfo for each
        // already-registered tag, so nested REF fields can reference the
        // real typeInfo object (not a name placeholder) when building the
        // parent struct. Mirrors the `typesByTag.get(tag)` pattern in the
        // scanner-generated `BUILD_ALL_TYPES` body.
        const typesByTag = new Map();
        for (const tag of ordered) {
            if (this.foryRegistered.has(tag)) {
                resolved.add(tag);
                continue;
            }
            const td = typeDefs.byTag.get(tag);
            if (!td)
                continue;
            const cls = this.getOrCreateFromTypeDef(tag, td);
            const foryFields = {};
            for (const f of td.fields) {
                foryFields[f.name] = foryFieldTypeFromCanonical(f, Type, typeDefs, typesByTag);
            }
            const { namespace, typeName } = splitWireTag(tag);
            const typeStruct = Type.struct({ namespace, typeName }, foryFields, { withConstructor: true });
            typeStruct.initMeta(cls);
            codec.registerType(typeStruct);
            registerScalarPlan(tag, scalarPlanFromCanonical(td, typeDefs));
            this.foryRegistered.add(tag);
            typesByTag.set(tag, typeStruct);
            resolved.add(tag);
        }
        return resolved;
    }
    getOrCreateFromTypeDef(tag, td) {
        let type = this.types.get(tag);
        if (!type) {
            type = createDynamicType(tag, td.fields.map(canonicalToManifestField));
            this.types.set(tag, type);
        }
        return type;
    }
}
/**
 * Canonical `type_primitive` -> Fory type (see `wire-types.ts`; e.g.
 * `"varint32"` is `Type.int32()`, `"int32"` is the fixed encoding).
 * Unknown names fall back to string so decode surfaces a value instead of
 * crashing.
 */
function foryPrimitiveForCanonical(primName, Type) {
    try {
        return foryTypeFor(primName, Type);
    }
    catch {
        return Type.string();
    }
}
/**
 * Topologically sort the set of TypeDefs reachable from `roots`, leaves
 * first. Used by `registerFromTypeDefs` so nested struct types are
 * registered before parents reference them — matches the ordering
 * emitted by the `aster-gen` scanner into `WIRE_TYPES`.
 *
 * Back-edges (cycles via SELF_REF) are broken by visit order: a node
 * that re-enters the DFS while already on the stack is ignored as a
 * self-reference, exactly like the scanner's SCC handling.
 */
function topoSortReachable(roots, typeDefs) {
    const ordered = [];
    const visited = new Set();
    const onStack = new Set();
    const refTag = (hashHex) => {
        const nested = typeDefs.byHash.get(hashHex);
        return nested ? `${nested.package}/${nested.name}` : undefined;
    };
    const collectChildren = (td) => {
        const out = [];
        for (const f of td.fields) {
            if (f.typeKind === TypeKind.REF) {
                const tag = refTag(f.typeRef);
                if (tag)
                    out.push(tag);
            }
            if (f.container !== ContainerKind.NONE && f.containerKeyKind === TypeKind.REF) {
                const tag = refTag(f.containerKeyRef);
                if (tag)
                    out.push(tag);
            }
        }
        return out;
    };
    const visit = (tag) => {
        if (visited.has(tag) || onStack.has(tag))
            return;
        const td = typeDefs.byTag.get(tag);
        if (!td)
            return;
        onStack.add(tag);
        for (const child of collectChildren(td))
            visit(child);
        onStack.delete(tag);
        visited.add(tag);
        ordered.push(tag);
    };
    for (const r of roots)
        visit(r);
    return ordered;
}
function foryFieldTypeFromCanonical(f, Type, typeDefs, typesByTag) {
    // Clone before marking nullable: struct TypeInfos are shared.
    const wrap = (inner) => (f.optional ? inner.clone().setNullable(true) : inner);
    const resolveRef = (typeRefHex) => {
        const nested = typeDefs.byHash.get(typeRefHex);
        if (!nested)
            return undefined;
        const nestedTag = `${nested.package}/${nested.name}`;
        return typesByTag.get(nestedTag);
    };
    const resolveLeaf = (kind, primitive, typeRefHex) => {
        if (kind === TypeKind.PRIMITIVE)
            return foryPrimitiveForCanonical(primitive, Type);
        if (kind === TypeKind.SELF_REF && f.selfRefName) {
            // Back-edge in a cyclic graph: refer to the struct by name; Fory
            // resolves it when generating the serializer.
            const { namespace, typeName } = splitWireTag(f.selfRefName);
            return Type.struct({ namespace, typeName });
        }
        if (kind === TypeKind.REF) {
            const ref = resolveRef(typeRefHex);
            if (ref)
                return ref;
            // Nested struct wasn't registered yet — topological sort should
            // prevent this, so reaching here means either a missing TypeDef
            // blob or a cycle not caught by SELF_REF. Fall back to string.
            return Type.string();
        }
        return Type.string();
    };
    if (f.container === ContainerKind.LIST || f.container === ContainerKind.SET) {
        const element = resolveLeaf(f.typeKind, f.typePrimitive, f.typeRef);
        const container = f.container === ContainerKind.SET
            ? Type.set(element)
            : Type.list(element);
        return wrap(container);
    }
    if (f.container === ContainerKind.MAP) {
        const keyType = resolveLeaf(f.containerKeyKind, f.containerKeyPrimitive, f.containerKeyRef);
        const valType = resolveLeaf(f.typeKind, f.typePrimitive, f.typeRef);
        return wrap(Type.map(keyType, valType));
    }
    if (f.typeKind === TypeKind.REF) {
        const ref = resolveRef(f.typeRef);
        return wrap(ref ?? Type.string());
    }
    if (f.typeKind === TypeKind.SELF_REF) {
        return wrap(resolveLeaf(f.typeKind, f.typePrimitive, f.typeRef));
    }
    if (f.typeKind === TypeKind.PRIMITIVE) {
        return wrap(foryPrimitiveForCanonical(f.typePrimitive, Type));
    }
    return wrap(Type.string());
}
/** The codec's uuid / ulid / date / decimal conversion plan for a TypeDef. */
function scalarPlanFromCanonical(td, typeDefs) {
    const leaf = (kind, primitive, typeRef, selfRef) => {
        if (kind === TypeKind.PRIMITIVE)
            return scalarLeafFor(primitive);
        if (kind === TypeKind.REF) {
            const nested = typeDefs.byHash.get(typeRef);
            return nested ? { kind: 'ref', tag: `${nested.package}/${nested.name}` } : { kind: 'none' };
        }
        if (kind === TypeKind.SELF_REF && selfRef) {
            const { namespace, typeName } = splitWireTag(selfRef);
            return { kind: 'ref', tag: `${namespace}/${typeName}` };
        }
        return { kind: 'none' };
    };
    return td.fields.map((f) => {
        const value = leaf(f.typeKind, f.typePrimitive, f.typeRef, f.selfRefName);
        switch (f.container) {
            case ContainerKind.LIST: return { name: f.name, container: 'list', value };
            case ContainerKind.SET: return { name: f.name, container: 'set', value };
            case ContainerKind.MAP:
                return {
                    name: f.name,
                    container: 'map',
                    value,
                    key: leaf(f.containerKeyKind, f.containerKeyPrimitive, f.containerKeyRef, ''),
                };
            default: return { name: f.name, container: 'none', value };
        }
    });
}
/** Defaults for the canonical scalars a TypeDef field can hold (the string forms). */
function canonicalScalarDefault(primitive) {
    switch (primitive) {
        case 'uuid': return '00000000-0000-0000-0000-000000000000';
        case 'ulid': return '00000000000000000000000000';
        case 'date': return '1970-01-01';
        case 'timestamp': return new Date(0);
    }
    return primitive === 'decimal' || primitive.startsWith('decimal(') ? new Decimal(0n) : undefined;
}
function canonicalToManifestField(f) {
    // `defaultForField` branches on `kind` to produce container defaults
    // (empty list / empty Map). Without a correct `kind` here, container
    // fields fall through to `null`, which Fory then rejects at encode
    // time as "field X is not nullable". We also emit a legacy `type`
    // string so flat-manifest consumers still work.
    let kind;
    let legacyType;
    if (f.container === ContainerKind.LIST || f.container === ContainerKind.SET) {
        kind = 'list';
        legacyType = 'list';
    }
    else if (f.container === ContainerKind.MAP) {
        kind = 'map';
        legacyType = 'map';
    }
    else if (f.typeKind === TypeKind.PRIMITIVE) {
        kind = primitiveToManifestKind(f.typePrimitive);
        legacyType = f.typePrimitive;
    }
    else if (f.typeKind === TypeKind.REF) {
        kind = 'ref';
        legacyType = 'ref';
    }
    else {
        kind = 'string';
        legacyType = 'string';
    }
    // An optional uuid / ulid / date / decimal starts as null: an empty
    // string is not a value of those types.
    if (f.optional && f.container === ContainerKind.NONE && f.typeKind === TypeKind.PRIMITIVE
        && scalarLeafFor(f.typePrimitive).kind !== 'none') {
        kind = 'ref';
    }
    const field = {
        name: f.name,
        type: legacyType,
        required: f.required,
        default: f.container === ContainerKind.NONE && f.typeKind === TypeKind.PRIMITIVE && !f.optional
            ? canonicalScalarDefault(f.typePrimitive)
            : undefined,
        kind,
    };
    return field;
}
function primitiveToManifestKind(primName) {
    switch (primName) {
        case 'string':
        case 'uuid':
        case 'ulid':
        case 'date':
            return 'string';
        case 'bool':
            return 'bool';
        case 'binary':
            return 'bytes';
        case 'float32':
        case 'float64':
            return 'float';
        default:
            // int8/16/32/64, uint8/16/32/64, timestamp, etc. all default to
            // int — defaultForField only needs a numeric default here.
            return 'int';
    }
}
/** Get a default value from a v1-schema field dict, falling back to the legacy
 *  type-string form. */
function defaultForField(field) {
    const kind = field.kind;
    if (typeof kind === 'string') {
        switch (kind) {
            case 'string':
            case 'enum':
                return '';
            case 'int':
            case 'float':
                return 0;
            case 'bool':
                return false;
            case 'bytes':
                return new Uint8Array(0);
            case 'list':
                return [];
            case 'map':
                // Fory's xlang map serializer calls `.entries()` and `.size`,
                // which only exist on real Map objects. Plain `{}` here produces
                // "v.tags.entries is not a function" at encode time.
                return new Map();
            case 'ref':
                return null;
            default:
                return null;
        }
    }
    return defaultForType(field.type ?? 'string');
}
/** Get default value for a field type string. */
function defaultForType(typeStr) {
    switch (typeStr) {
        case 'str':
        case 'string':
            return '';
        case 'int':
        case 'int32':
        case 'int64':
        case 'float':
        case 'float32':
        case 'float64':
        case 'number':
            return 0;
        case 'bool':
        case 'boolean':
            return false;
        case 'bytes':
            return new Uint8Array(0);
        default:
            if (typeStr.startsWith('list[') || typeStr.startsWith('List['))
                return [];
            if (typeStr.startsWith('dict[') || typeStr.startsWith('Dict[') || typeStr.startsWith('Map['))
                return new Map();
            return null;
    }
}
//# sourceMappingURL=dynamic.js.map