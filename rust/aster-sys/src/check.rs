//! The start-up checks: ABI version, then every struct's layout.

use std::fmt;

use crate::bindings::{
    aster_abi_layouts, aster_abi_version, aster_field_layout_t, aster_type_layout_t,
    ASTER_ABI_VERSION_MAJOR, ASTER_ABI_VERSION_MINOR, ASTER_STATUS_OK,
};

/// Why the loaded library cannot be used with these bindings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbiError {
    /// The library's major version differs, or its minor version is older
    /// than the one these bindings were generated for.
    Version {
        library: (u32, u32, u32),
        generated: (u32, u32),
    },
    /// The library did not return its layout table.
    NoLayoutTable { status: i32 },
    /// A struct these bindings use is not in the library's table.
    MissingType { ty: &'static str },
    /// A struct's size or alignment differs.
    Type {
        ty: &'static str,
        what: &'static str,
        library: u64,
        generated: u64,
    },
    /// A field is absent from the library's struct.
    MissingField {
        ty: &'static str,
        field: &'static str,
    },
    /// A field's offset or size differs.
    Field {
        ty: &'static str,
        field: &'static str,
        what: &'static str,
        library: u64,
        generated: u64,
    },
}

impl fmt::Display for AbiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Version { library: (ma, mi, pa), generated: (gma, gmi) } => write!(
                f,
                "the Aster library is ABI {ma}.{mi}.{pa}; these bindings need {gma}.x with minor {gmi} or newer"
            ),
            Self::NoLayoutTable { status } => write!(
                f,
                "the Aster library returned no layout table (aster_abi_layouts status {status})"
            ),
            Self::MissingType { ty } => write!(f, "the Aster library has no struct {ty}"),
            Self::Type { ty, what, library, generated } => write!(
                f,
                "{ty}: the Aster library's {what} is {library}, these bindings expect {generated}"
            ),
            Self::MissingField { ty, field } => {
                write!(f, "{ty}.{field}: the Aster library's struct has no such field")
            }
            Self::Field { ty, field, what, library, generated } => write!(
                f,
                "{ty}.{field}: the Aster library's {what} is {library}, these bindings expect {generated}"
            ),
        }
    }
}

impl std::error::Error for AbiError {}

/// One struct as these bindings see it.
pub(crate) struct Layout {
    pub(crate) name: &'static str,
    pub(crate) size: u64,
    pub(crate) align: u64,
    pub(crate) fields: &'static [(&'static str, u64, u64)],
}

/// Every struct's layout, computed by the compiler from the generated types.
macro_rules! generated_layouts {
    ($( $ty:ident { $($field:ident),* $(,)? }; )+) => {
        pub(crate) const LAYOUTS: &[Layout] = &[ $(
            Layout {
                name: stringify!($ty),
                size: core::mem::size_of::<crate::bindings::$ty>() as u64,
                align: core::mem::align_of::<crate::bindings::$ty>() as u64,
                fields: &[ $( (
                    stringify!($field),
                    core::mem::offset_of!(crate::bindings::$ty, $field) as u64,
                    field_size!(crate::bindings::$ty, $field),
                ) ),* ],
            }
        ),+ ];
    };
}

/// The size of a field, in a const context: a raw place projection on
/// uninitialised storage, which reads nothing.
macro_rules! field_size {
    ($ty:ty, $field:ident) => {{
        const fn size_of_pointee<F>(_: *const F) -> u64 {
            core::mem::size_of::<F>() as u64
        }
        let storage = core::mem::MaybeUninit::<$ty>::uninit();
        let base = storage.as_ptr();
        // SAFETY: `base` points at live (uninitialised) storage; `&raw const`
        // projects to the field without reading it.
        size_of_pointee(unsafe { &raw const (*base).$field })
    }};
}

include!("layouts.rs");

/// Refuse a library whose packed version (`aster_abi_version()`) has another
/// major, or an older minor, than these bindings were generated for.
pub fn check_version(library: u32) -> Result<(), AbiError> {
    let (major, minor, patch) = (library >> 16, (library >> 8) & 0xff, library & 0xff);
    if major != ASTER_ABI_VERSION_MAJOR || minor < ASTER_ABI_VERSION_MINOR {
        return Err(AbiError::Version {
            library: (major, minor, patch),
            generated: (ASTER_ABI_VERSION_MAJOR, ASTER_ABI_VERSION_MINOR),
        });
    }
    Ok(())
}

fn text(bytes: &crate::bindings::aster_bytes_t) -> &[u8] {
    if bytes.ptr.is_null() {
        return &[];
    }
    // SAFETY: the table's names point at `len` bytes the library keeps for
    // its lifetime.
    unsafe { std::slice::from_raw_parts(bytes.ptr, bytes.len) }
}

fn fields(ty: &aster_type_layout_t) -> &[aster_field_layout_t] {
    if ty.fields.is_null() {
        return &[];
    }
    // SAFETY: `field_count` entries in the library's static memory.
    unsafe { std::slice::from_raw_parts(ty.fields, ty.field_count as usize) }
}

/// Compare every struct these bindings were generated with against a
/// library's layout table. Structs only the library knows are ignored.
/// Structs versioned by a leading `struct_size` field may be larger in a
/// newer library; all others must match in size and alignment.
///
/// # Safety
///
/// Every entry's `name`, and each of its `field_count` `fields` and their
/// names, must point at valid memory for as long as the call runs, as the
/// table `aster_abi_layouts` returns does (non-null pointers are read;
/// null ones count as empty).
pub unsafe fn check_layouts(table: &[aster_type_layout_t]) -> Result<(), AbiError> {
    for ours in LAYOUTS {
        let Some(theirs) = table.iter().find(|t| text(&t.name) == ours.name.as_bytes()) else {
            return Err(AbiError::MissingType { ty: ours.name });
        };
        // A struct that opens with a `struct_size` field is versioned: a newer
        // minor may append fields, so a larger library struct is accepted
        // (the fields these bindings know are still checked below). Any
        // other struct must match exactly.
        let versioned = ours.fields.first().is_some_and(|f| f.0 == "struct_size");
        for (what, library, generated, grown_ok) in [
            ("size", theirs.size, ours.size, versioned),
            ("alignment", theirs.align, ours.align, false),
        ] {
            if library != generated && !(grown_ok && library > generated) {
                return Err(AbiError::Type {
                    ty: ours.name,
                    what,
                    library,
                    generated,
                });
            }
        }
        let library_fields = fields(theirs);
        for &(field, offset, size) in ours.fields {
            let Some(found) = library_fields
                .iter()
                .find(|f| text(&f.name) == field.as_bytes())
            else {
                return Err(AbiError::MissingField {
                    ty: ours.name,
                    field,
                });
            };
            for (what, library, generated) in
                [("offset", found.offset, offset), ("size", found.size, size)]
            {
                if library != generated {
                    return Err(AbiError::Field {
                        ty: ours.name,
                        field,
                        what,
                        library,
                        generated,
                    });
                }
            }
        }
    }
    Ok(())
}

/// Check the loaded library before any other call: its ABI version first,
/// then every struct's layout.
///
/// A library older than ABI 9.19 has no `aster_abi_layouts`, and this crate
/// links that symbol directly, so such a library is refused by the dynamic
/// loader before `main` runs; `check_version` only ever sees 9.19 or newer.
pub fn verify() -> Result<(), AbiError> {
    // SAFETY: callable before any other Aster call.
    check_version(unsafe { aster_abi_version() })?;
    let mut table: *const aster_type_layout_t = std::ptr::null();
    let mut len = 0u64;
    // SAFETY: valid out pointers; the table is static library memory.
    let status = unsafe { aster_abi_layouts(&mut table, &mut len) };
    if status != ASTER_STATUS_OK as i32 || table.is_null() {
        return Err(AbiError::NoLayoutTable { status });
    }
    // SAFETY: `len` entries in static library memory, whose pointers are the
    // library's own static data.
    unsafe { check_layouts(std::slice::from_raw_parts(table, len as usize)) }
}
