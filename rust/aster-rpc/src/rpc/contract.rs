//! Contract identity for RPC payload types.
//!
//! `#[derive(AsterType)]` generates [`AsterType`] and [`WireField`] impls that build a
//! [`TypeDef`] with the builders here. The canonical bytes and the BLAKE3 hash that make a
//! type's identity are computed by the library (`aster_canonical_bytes`, `aster_blake3_hex`,
//! `aster_contract_id`), as the Go binding does (`bindings/go/contract.go`); this module builds
//! the JSON they take. Identity is therefore cross-binding stable and independent of the Fory
//! version. A type has the same hash in every binding.
//!
//! The JSON the data types serialize to is the one the library reads.
//!
//! Recursive payload types (a type whose field graph reaches itself) are not resolved yet: the
//! library's `SELF_REF` rule needs the strongly connected components of the graph, and a
//! recursive type panics with a message that says so.

use std::borrow::Cow;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::abi::generated::{blake3_hex, canonical_bytes, contract_id as abi_contract_id};

pub use fory_core::types::{Date, Decimal, Timestamp};
/// The unscaled value of a [`Decimal`] (`Decimal::new(unscaled, scale)`).
pub use num_bigint::BigInt;

// ---------------------------------------------------------------- data types --

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TypeKind {
    Primitive,
    Ref,
    SelfRef,
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerKind {
    None,
    List,
    Set,
    Map,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TypeDefKind {
    Message,
    Enum,
    Union,
}

/// How a method moves messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MethodPattern {
    Unary,
    ServerStream,
    ClientStream,
    BidiStream,
}

impl MethodPattern {
    /// The ABI's pattern name (`aster_rpc_open` takes the pattern as a number).
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Unary => "unary",
            Self::ServerStream => "server_stream",
            Self::ClientStream => "client_stream",
            Self::BidiStream => "bidi_stream",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityKind {
    Role,
    AnyOf,
    AllOf,
}

/// Whether a service's instances are shared or one per session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    #[default]
    Shared,
    /// One service instance per client session. The legacy spelling `stream` is accepted on
    /// input.
    #[serde(alias = "stream")]
    Session,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldDef {
    /// Accepted on input but not trusted: the canonical encoder derives ids from the
    /// NFC-sorted field names.
    #[serde(default)]
    pub id: i32,
    pub name: String,
    pub type_kind: TypeKind,
    pub type_primitive: String,
    /// Hex-encoded bytes.
    pub type_ref: String,
    pub self_ref_name: String,
    pub optional: bool,
    pub ref_tracked: bool,
    pub container: ContainerKind,
    pub container_key_kind: TypeKind,
    pub container_key_primitive: String,
    /// Hex-encoded bytes.
    pub container_key_ref: String,
    /// True if the field has no declared default.
    #[serde(default = "default_true")]
    pub required: bool,
    /// Hex-encoded canonical XLANG bytes of the declared default value when
    /// `required = false`; empty when `required = true`.
    #[serde(default)]
    pub default_value: String,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnumValueDef {
    pub name: String,
    pub value: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnionVariantDef {
    pub name: String,
    pub id: i32,
    /// Hex-encoded bytes.
    pub type_ref: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeDef {
    pub kind: TypeDefKind,
    pub package: String,
    pub name: String,
    #[serde(default)]
    pub fields: Vec<FieldDef>,
    #[serde(default)]
    pub enum_values: Vec<EnumValueDef>,
    #[serde(default)]
    pub union_variants: Vec<UnionVariantDef>,
}

/// A Gate 3 capability requirement (`#[rpc(requires = require_role("operator"))]`), enforced
/// by the library against the caller's attributes before the handler runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityRequirement {
    pub kind: CapabilityKind,
    pub roles: Vec<String>,
}

/// Require a single role.
pub fn require_role(role: impl Into<String>) -> CapabilityRequirement {
    CapabilityRequirement {
        kind: CapabilityKind::Role,
        roles: vec![role.into()],
    }
}

/// Require at least one of the listed roles.
pub fn require_any_of<I, S>(roles: I) -> CapabilityRequirement
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    CapabilityRequirement {
        kind: CapabilityKind::AnyOf,
        roles: roles.into_iter().map(Into::into).collect(),
    }
}

/// Require all of the listed roles.
pub fn require_all_of<I, S>(roles: I) -> CapabilityRequirement
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    CapabilityRequirement {
        kind: CapabilityKind::AllOf,
        roles: roles.into_iter().map(Into::into).collect(),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MethodDef {
    pub name: String,
    pub pattern: MethodPattern,
    /// Hex-encoded 32-byte BLAKE3 hash.
    pub request_type: String,
    /// Hex-encoded 32-byte BLAKE3 hash.
    pub response_type: String,
    pub idempotent: bool,
    pub default_timeout: f64,
    #[serde(default)]
    pub requires: Option<CapabilityRequirement>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServiceContract {
    pub name: String,
    pub version: i32,
    #[serde(default)]
    pub methods: Vec<MethodDef>,
    #[serde(default)]
    pub serialization_modes: Vec<String>,
    #[serde(default)]
    pub scoped: ScopeKind,
    #[serde(default)]
    pub requires: Option<CapabilityRequirement>,
    #[serde(default)]
    pub producer_language: String,
}

/// What a service publishes: its contract and the payload `TypeDef`s that contract references.
#[derive(Debug, Clone)]
pub struct ContractArtifacts {
    pub contract: ServiceContract,
    pub type_defs: Vec<TypeDef>,
}

// ------------------------------------------------------------------- hashing --

/// The 32-byte BLAKE3 hash of a type's canonical bytes: its cross-binding identity. Both steps
/// run in the library.
///
/// # Panics
///
/// When the library cannot be used (an incompatible ABI, a malformed definition): the derive
/// calls this.
pub fn type_def_hash(def: &TypeDef) -> [u8; 32] {
    hash_or_panic(def)
        .unwrap_or_else(|e| panic!("aster: cannot compute the type hash of `{}`: {e}", fqn(def)))
}

fn hash_or_panic(def: &TypeDef) -> Result<[u8; 32], String> {
    crate::abi::core::ready().map_err(|e| e.to_string())?;
    let json = serde_json::to_vec(def).map_err(|e| e.to_string())?;
    let canonical = canonical_bytes(b"TypeDef", &json).map_err(|e| e.to_string())?;
    let hex = blake3_hex(&canonical).map_err(|e| e.to_string())?;
    let mut out = [0u8; 32];
    hex::decode_to_slice(&hex, &mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

fn fqn(def: &TypeDef) -> String {
    if def.package.is_empty() {
        def.name.clone()
    } else {
        format!("{}.{}", def.package, def.name)
    }
}

/// The cross-binding contract id (hex BLAKE3) of a service contract, computed by the library.
///
/// # Panics
///
/// If the Aster library cannot be used: it was not found, or its ABI or struct layouts
/// differ from the ones this crate was built for. The message says which. Also if the library
/// cannot hash the contract; that message names the service.
pub fn contract_id(sc: &ServiceContract) -> String {
    if let Err(e) = crate::abi::core::ready() {
        crate::abi::core::infallible(Err(e), "aster_abi_accept")
    }
    let compute = || -> Result<String, String> {
        let json = serde_json::to_vec(sc).map_err(|e| e.to_string())?;
        let id = abi_contract_id(&json).map_err(|e| e.to_string())?;
        String::from_utf8(id).map_err(|e| e.to_string())
    };
    compute().unwrap_or_else(|e| {
        panic!(
            "aster: cannot compute the contract id of `{}`: {e}",
            sc.name
        )
    })
}

// --------------------------------------------------------------------- traits --

/// A type that can appear as an RPC payload: it has a contract [`TypeDef`] and a stable,
/// cross-binding type hash. Generated by `#[derive(AsterType)]`.
pub trait AsterType {
    /// The contract type descriptor for this type, with references to other named types
    /// resolved.
    fn aster_type_def() -> TypeDef;

    /// This type's `TypeDef` with references to other derived types left symbolic.
    /// `#[derive(AsterType)]` implements it; a hand-written impl whose references are hashes
    /// already can keep the default.
    fn aster_type_shape() -> TypeShape {
        TypeShape::resolved(Self::aster_type_def())
    }

    /// BLAKE3 hash of the canonical type bytes: the type's cross-binding identity, used as
    /// `MethodDef.request_type` / `response_type` and as a `Ref` target.
    fn aster_type_hash() -> [u8; 32] {
        type_def_hash(&Self::aster_type_def())
    }

    /// Hex form of [`aster_type_hash`](AsterType::aster_type_hash).
    fn aster_type_hash_hex() -> String {
        hex::encode(Self::aster_type_hash())
    }
}

/// Produces a type's [`TypeShape`]: `<T as AsterType>::aster_type_shape`.
pub type ShapeFn = fn() -> TypeShape;

/// Leaf type descriptor: the `(type_kind, type_primitive, type_ref)` a field's element, value or
/// scalar type contributes to a `FieldDef`.
pub struct Leaf {
    kind: TypeKind,
    primitive: Cow<'static, str>,
    type_ref: Vec<u8>,
    target: Option<ShapeFn>,
}

impl Leaf {
    /// A primitive leaf with the given canonical type name (e.g. `"string"`).
    pub fn primitive(name: &'static str) -> Self {
        Leaf {
            kind: TypeKind::Primitive,
            primitive: Cow::Borrowed(name),
            type_ref: Vec::new(),
            target: None,
        }
    }

    /// A primitive leaf whose canonical type name is built at run time, such as a parameterised
    /// `decimal(18,4)`.
    pub fn primitive_owned(name: String) -> Self {
        Leaf {
            kind: TypeKind::Primitive,
            primitive: Cow::Owned(name),
            type_ref: Vec::new(),
            target: None,
        }
    }

    /// A reference to another contract type, by its 32-byte hash.
    pub fn reference(hash: [u8; 32]) -> Self {
        Leaf {
            kind: TypeKind::Ref,
            primitive: Cow::Borrowed(""),
            type_ref: hash.to_vec(),
            target: None,
        }
    }

    /// A reference to another contract type, by the function producing its [`TypeShape`].
    /// Used by `#[derive(AsterType)]`.
    pub fn named(shape: ShapeFn) -> Self {
        Leaf {
            kind: TypeKind::Ref,
            primitive: Cow::Borrowed(""),
            type_ref: Vec::new(),
            target: Some(shape),
        }
    }
}

/// A `FieldDef` whose value / map-key leaf may still name a derived type.
pub struct ShapeField {
    def: FieldDef,
    value: Option<ShapeFn>,
    key: Option<ShapeFn>,
}

/// A `UnionVariantDef` whose payload may still name a derived type.
pub struct ShapeVariant {
    def: UnionVariantDef,
    target: Option<ShapeFn>,
}

/// A type's `TypeDef` with references to derived types left symbolic (as [`ShapeFn`]s).
pub struct TypeShape {
    def: TypeDef,
    fields: Vec<(Option<ShapeFn>, Option<ShapeFn>)>,
    variants: Vec<Option<ShapeFn>>,
}

impl TypeShape {
    /// A shape whose references are all hashes already (no graph edges).
    pub fn resolved(def: TypeDef) -> Self {
        let fields = vec![(None, None); def.fields.len()];
        let variants = vec![None; def.union_variants.len()];
        TypeShape {
            def,
            fields,
            variants,
        }
    }
}

/// Resolve the type `root` describes, together with every derived type it reaches, into its
/// contract `TypeDef`: each reference becomes the hash of the type it names.
///
/// # Panics
///
/// When the type graph is recursive (see the module docs), or the library cannot hash a type.
pub fn resolve_type_def(root: ShapeFn) -> TypeDef {
    resolve(root, &mut Vec::new(), &mut HashMap::new())
}

fn resolve(
    shape: ShapeFn,
    stack: &mut Vec<String>,
    memo: &mut HashMap<String, TypeDef>,
) -> TypeDef {
    let TypeShape {
        mut def,
        fields,
        variants,
    } = shape();
    let name = fqn(&def);
    if let Some(done) = memo.get(&name) {
        return done.clone();
    }
    if stack.contains(&name) {
        panic!(
            "aster: cannot compute the contract identity of `{}`: the payload type is recursive \
             (`{}`), and the SDK does not resolve self references yet",
            stack.first().cloned().unwrap_or_default(),
            stack.join(" -> ") + " -> " + &name
        );
    }
    stack.push(name.clone());
    let hash_of =
        |target: ShapeFn, stack: &mut Vec<String>, memo: &mut HashMap<String, TypeDef>| {
            let resolved = resolve(target, stack, memo);
            hex::encode(type_def_hash(&resolved))
        };
    for (field, (value, key)) in def.fields.iter_mut().zip(fields) {
        if let Some(target) = value {
            field.type_ref = hash_of(target, stack, memo);
        }
        if let Some(target) = key {
            field.container_key_ref = hash_of(target, stack, memo);
        }
    }
    for (variant, target) in def.union_variants.iter_mut().zip(variants) {
        if let Some(target) = target {
            variant.type_ref = hash_of(target, stack, memo);
        }
    }
    stack.pop();
    memo.insert(name, def.clone());
    def
}

/// Describes how a Rust type appears as a contract field leaf. Implemented for scalars below
/// and for user payload types via `#[derive(AsterType)]`.
///
/// Byte buffers and containers (`[u8; N]`, `Vec<T>`, sets, maps) have no impl: the derive
/// recognises them by how the field is written. A field declared through a type alias reaches
/// this trait instead, so the diagnostic says to spell the type out.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an Aster wire type",
    label = "no Aster contract mapping for `{Self}`",
    note = "if this field is written through a type alias of a byte array, `Vec`, set or map \
            (e.g. `type Hash32 = [u8; 32]`), spell the type out in the field: `#[derive(AsterType)]` \
            and Fory both classify byte buffers and containers by their written syntax",
    note = "if `{Self}` is your own struct or enum, derive `AsterType` for it"
)]
pub trait WireField {
    fn leaf() -> Leaf;

    /// Register this type and its transitive payload dependencies into a [`PayloadRegistry`],
    /// deduplicating by `TypeId`. Scalars are a no-op; `#[derive(AsterType)]` structs override
    /// this to register themselves by wire name and recurse into every field's type.
    fn register_payload(_reg: &mut PayloadRegistry) {}

    /// Add this type's contract `TypeDef` and those of its transitive payload dependencies to
    /// `set`, deduplicating by `TypeId`.
    fn collect_type_defs(_set: &mut TypeDefSet) {}
}

/// The payload `TypeDef`s of a contract, collected transitively from each method's request and
/// response type by [`WireField::collect_type_defs`].
#[derive(Default)]
pub struct TypeDefSet {
    seen: std::collections::HashSet<std::any::TypeId>,
    defs: Vec<TypeDef>,
}

impl TypeDefSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `T`; `false` when it was already collected.
    pub fn mark_seen<T: 'static>(&mut self) -> bool {
        self.seen.insert(std::any::TypeId::of::<T>())
    }

    pub fn push(&mut self, def: TypeDef) {
        self.defs.push(def);
    }

    /// The collected definitions, in first-visit order.
    pub fn into_defs(self) -> Vec<TypeDef> {
        self.defs
    }
}

/// A Fory runtime under construction for **one payload root type** (a method's request or
/// response) and its transitive field tree.
///
/// Fory's `#[derive(ForyStruct)]` allocates each type a `type_index()` from a per-crate counter
/// that restarts at 0 in every crate, and registration claims the index unconditionally, so
/// two types from different crates can collide inside one runtime. The `#[aster::service]`
/// macro builds one runtime per payload root; this registry tracks occupied indices so the
/// irreducible case, a collision within one root's field tree, fails with a diagnostic naming
/// both wire types.
pub struct PayloadRegistry {
    fory: fory_core::Fory,
    seen: std::collections::HashSet<std::any::TypeId>,
    wire_name_by_index: HashMap<u32, String>,
}

impl PayloadRegistry {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        PayloadRegistry {
            fory: super::codec::new_payload_fory(),
            seen: std::collections::HashSet::new(),
            wire_name_by_index: HashMap::new(),
        }
    }

    /// Record `T` as visited. Returns `false` when `T` was already walked.
    pub fn mark_seen<T: 'static>(&mut self) -> bool {
        self.seen.insert(std::any::TypeId::of::<T>())
    }

    /// Register `T` under `wire_name`, panicking with an actionable diagnostic on a Fory
    /// type-index collision.
    pub fn register<T>(&mut self, wire_name: &str)
    where
        T: fory_core::StructSerializer + fory_core::Serializer<Target = T> + 'static,
    {
        self.register_inner::<T>(wire_name, false)
    }

    /// Register a data-carrying enum (`#[derive(ForyUnion)]`) under `wire_name`.
    pub fn register_union<T>(&mut self, wire_name: &str)
    where
        T: fory_core::StructSerializer + fory_core::Serializer<Target = T> + 'static,
    {
        self.register_inner::<T>(wire_name, true)
    }

    fn register_inner<T>(&mut self, wire_name: &str, union: bool)
    where
        T: fory_core::StructSerializer + fory_core::Serializer<Target = T> + 'static,
    {
        let index = T::type_index();
        if let Some(prev) = self.wire_name_by_index.get(&index) {
            panic!(
                "aster: Fory type-index collision: payload types `{prev}` and `{wire_name}` \
                 both have per-crate Fory type index {index}, so they cannot share one payload \
                 runtime. Fory allocates `type_index()` per crate (restarting at 0), so \
                 this happens when one payload type's field tree spans types defined in two \
                 crates. Workarounds: move both types into the same crate, or reorder the \
                 `#[derive(ForyStruct)]` items in one crate so their indices no longer clash."
            );
        }
        let registered = if union {
            self.fory.register_union_by_name::<T>(wire_name)
        } else {
            self.fory.register_by_name::<T>(wire_name)
        };
        registered.unwrap_or_else(|e| {
            panic!("aster: failed to register payload type `{wire_name}`: {e}")
        });
        self.wire_name_by_index.insert(index, wire_name.to_string());
    }

    /// Finish registration and yield the configured Fory runtime.
    pub fn into_fory(self) -> fory_core::Fory {
        self.fory
    }
}

macro_rules! prim_wire {
    ($t:ty, $name:literal) => {
        impl WireField for $t {
            fn leaf() -> Leaf {
                Leaf::primitive($name)
            }
        }
    };
}

// Integer widths map to their Fory wire encoding name: `i32` / `i64` are zig-zag varints.
// `Vec<u8>` is handled by the derive as `binary`, not through this trait.
prim_wire!(bool, "bool");
prim_wire!(String, "string");
prim_wire!(i8, "int8");
prim_wire!(i16, "int16");
prim_wire!(i32, "varint32");
prim_wire!(i64, "varint64");
prim_wire!(u16, "uint16");
prim_wire!(u32, "var_uint32");
prim_wire!(u64, "var_uint64");
prim_wire!(f32, "float32");
prim_wire!(f64, "float64");
prim_wire!(Timestamp, "timestamp");
prim_wire!(Date, "date");
prim_wire!(Decimal, "decimal");

/// `Box<T>` is transparent: Fory writes the boxed value, and the contract describes `T`.
impl<T: WireField> WireField for Box<T> {
    fn leaf() -> Leaf {
        T::leaf()
    }

    fn register_payload(reg: &mut PayloadRegistry) {
        T::register_payload(reg)
    }

    fn collect_type_defs(set: &mut TypeDefSet) {
        T::collect_type_defs(set)
    }
}

// ------------------------------------------------------------------- builders --

/// Build a [`TypeShape`] for a message (struct). Used by the derive.
pub fn message_shape(package: &str, name: &str, fields: Vec<ShapeField>) -> TypeShape {
    let (defs, targets) = fields
        .into_iter()
        .map(|f| (f.def, (f.value, f.key)))
        .unzip();
    TypeShape {
        def: message_type_def(package, name, defs),
        fields: targets,
        variants: Vec::new(),
    }
}

/// Build a [`TypeShape`] for a union (data-carrying enum). Used by the derive.
pub fn union_shape(package: &str, name: &str, variants: Vec<ShapeVariant>) -> TypeShape {
    let (defs, targets) = variants.into_iter().map(|v| (v.def, v.target)).unzip();
    TypeShape {
        def: union_type_def(package, name, defs),
        fields: Vec::new(),
        variants: targets,
    }
}

/// Build a union variant whose payload is the message `leaf` describes. Used by the derive.
pub fn shape_variant(name: &str, id: i32, leaf: Leaf) -> ShapeVariant {
    ShapeVariant {
        def: UnionVariantDef {
            name: name.to_string(),
            id,
            type_ref: hex::encode(&leaf.type_ref),
        },
        target: leaf.target,
    }
}

/// Build a `TypeDef` for a message (struct).
pub fn message_type_def(package: &str, name: &str, fields: Vec<FieldDef>) -> TypeDef {
    TypeDef {
        kind: TypeDefKind::Message,
        package: package.to_string(),
        name: name.to_string(),
        fields,
        enum_values: Vec::new(),
        union_variants: Vec::new(),
    }
}

/// Build a `TypeDef` for a union (data-carrying enum). Every variant's payload must itself be a
/// message.
pub fn union_type_def(package: &str, name: &str, variants: Vec<UnionVariantDef>) -> TypeDef {
    TypeDef {
        kind: TypeDefKind::Union,
        package: package.to_string(),
        name: name.to_string(),
        fields: Vec::new(),
        enum_values: Vec::new(),
        union_variants: variants,
    }
}

/// Build a `UnionVariantDef` from the derive's per-variant inputs.
pub fn make_union_variant(name: &str, id: i32, type_ref: [u8; 32]) -> UnionVariantDef {
    UnionVariantDef {
        name: name.to_string(),
        id,
        type_ref: hex::encode(type_ref),
    }
}

fn container_from_u8(c: u8) -> ContainerKind {
    match c {
        1 => ContainerKind::List,
        2 => ContainerKind::Set,
        3 => ContainerKind::Map,
        _ => ContainerKind::None,
    }
}

/// Build a `FieldDef` from per-field inputs. A leaf naming a derived type is resolved to that
/// type's hash here, so this suits only references that cannot close a cycle; the derive uses
/// [`shape_field`].
pub fn make_field(
    name: &str,
    leaf: Leaf,
    optional: bool,
    container: u8,
    key: Option<Leaf>,
    default_value: Option<Vec<u8>>,
) -> FieldDef {
    let resolve_leaf = |mut l: Leaf| {
        if let Some(target) = l.target.take() {
            l.type_ref = type_def_hash(&resolve_type_def(target)).to_vec();
        }
        l
    };
    shape_field(
        name,
        resolve_leaf(leaf),
        optional,
        container,
        key.map(resolve_leaf),
        default_value,
    )
    .def
}

/// Build a [`ShapeField`] from the derive's per-field inputs.
///
/// `default_value`: `None` means `required = true` (no declared default); `Some(bytes)` means
/// `required = false` with those canonical default bytes (section 11.3.2.3). `container`: 0 =
/// none, 1 = list, 2 = set, 3 = map. The field `id` is left 0: the canonical encoder re-derives
/// it from NFC-sorted name order.
pub fn shape_field(
    name: &str,
    leaf: Leaf,
    optional: bool,
    container: u8,
    key: Option<Leaf>,
    default_value: Option<Vec<u8>>,
) -> ShapeField {
    let (ck_kind, ck_prim, ck_ref, key_target) = match key {
        Some(k) => (
            k.kind,
            k.primitive.to_string(),
            hex::encode(&k.type_ref),
            k.target,
        ),
        None => (TypeKind::Primitive, String::new(), String::new(), None),
    };
    let required = default_value.is_none();
    let def = FieldDef {
        id: 0,
        name: name.to_string(),
        type_kind: leaf.kind,
        type_primitive: leaf.primitive.to_string(),
        type_ref: hex::encode(&leaf.type_ref),
        self_ref_name: String::new(),
        optional,
        ref_tracked: false,
        container: container_from_u8(container),
        container_key_kind: ck_kind,
        container_key_primitive: ck_prim,
        container_key_ref: ck_ref,
        required,
        default_value: default_value.map(hex::encode).unwrap_or_default(),
    };
    ShapeField {
        def,
        value: leaf.target,
        key: key_target,
    }
}

/// Canonical XLANG encoding of a scalar default value (section 11.3.2.3). Used by the derive
/// for `#[aster(default = ...)]`.
pub fn encode_scalar_default<T: ScalarDefault>(v: &T) -> Vec<u8> {
    v.encode_canonical()
}

/// Scalar types whose default value can be lowered into a contract. Mirrors the canonical wire
/// encoding of each scalar (`aster_transport_core::canonical`).
pub trait ScalarDefault {
    fn encode_canonical(&self) -> Vec<u8>;
}

fn write_varint(buf: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            buf.push(byte | 0x80);
        } else {
            buf.push(byte);
            break;
        }
    }
}

impl ScalarDefault for String {
    fn encode_canonical(&self) -> Vec<u8> {
        // `varint((utf8_len << 2) | 2)`, then the UTF-8 bytes.
        let mut b = Vec::new();
        write_varint(&mut b, ((self.len() as u64) << 2) | 2);
        b.extend_from_slice(self.as_bytes());
        b
    }
}
impl ScalarDefault for bool {
    fn encode_canonical(&self) -> Vec<u8> {
        vec![u8::from(*self)]
    }
}
impl ScalarDefault for i32 {
    fn encode_canonical(&self) -> Vec<u8> {
        let mut b = Vec::new();
        write_varint(&mut b, u64::from(((*self << 1) ^ (*self >> 31)) as u32));
        b
    }
}
impl ScalarDefault for i64 {
    fn encode_canonical(&self) -> Vec<u8> {
        let mut b = Vec::new();
        write_varint(&mut b, ((*self << 1) ^ (*self >> 63)) as u64);
        b
    }
}
impl ScalarDefault for f64 {
    /// A float default must be finite and normal (or zero); `-0.0` is normalised to `+0.0`.
    ///
    /// # Panics
    ///
    /// On a NaN, infinite or subnormal default: the Rust analogue of the decoration-time error
    /// the other bindings raise.
    fn encode_canonical(&self) -> Vec<u8> {
        let v = if *self == 0.0 { 0.0 } else { *self };
        assert!(
            v.is_finite() && !v.is_subnormal(),
            "aster: float default {v} is not allowed (must be finite and not subnormal)"
        );
        v.to_le_bytes().to_vec()
    }
}

#[cfg(all(test, aster_sdk_linked))]
mod tests {
    use super::*;

    #[test]
    fn scalar_defaults_have_the_canonical_encoding() {
        assert_eq!("".to_string().encode_canonical(), [2]);
        assert_eq!("ab".to_string().encode_canonical(), [10, b'a', b'b']);
        assert_eq!(true.encode_canonical(), [1]);
        assert_eq!(0i32.encode_canonical(), [0]);
        assert_eq!((-1i32).encode_canonical(), [1]);
        assert_eq!(150i64.encode_canonical(), [0xAC, 0x02]);
        assert_eq!(1.5f64.encode_canonical(), 1.5f64.to_le_bytes());
        assert_eq!((-0.0f64).encode_canonical(), 0.0f64.to_le_bytes());
    }

    fn message(name: &str, field: Leaf) -> TypeShape {
        message_shape(
            "t",
            name,
            vec![shape_field("f", field, false, 0, None, None)],
        )
    }

    fn leaf_shape() -> TypeShape {
        message("Leaf", Leaf::primitive("string"))
    }

    fn node_shape() -> TypeShape {
        message("Node", Leaf::named(leaf_shape))
    }

    fn cycle_a() -> TypeShape {
        message("A", Leaf::named(cycle_b))
    }

    fn cycle_b() -> TypeShape {
        message("B", Leaf::named(cycle_a))
    }

    #[test]
    fn a_reference_becomes_the_hash_of_the_type_it_names() {
        let leaf = resolve_type_def(leaf_shape);
        let node = resolve_type_def(node_shape);
        assert_eq!(node.fields[0].type_ref, hex::encode(type_def_hash(&leaf)));
        assert_ne!(type_def_hash(&leaf), type_def_hash(&node));
    }

    #[test]
    fn a_recursive_graph_names_the_limit() {
        let err = std::panic::catch_unwind(|| resolve_type_def(cycle_a)).expect_err("recursion");
        let text = err.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(
            text.contains("recursive") && text.contains("t.A -> t.B -> t.A"),
            "{text}"
        );
    }
}
