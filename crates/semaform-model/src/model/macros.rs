//! Declares the repetitive parts of the model types.

/// Declares a struct with private fields and a getter for each. `[ref]` returns a
/// reference, `[opt]` an optional reference, `[list]` a slice and `[copy]` a copy.
macro_rules! record {
    ($(#[$doc:meta])* $name:ident { $($(#[$field_doc:meta])* [$kind:tt] $field:ident: $type:ty,)* }) => {
        $(#[$doc])*
        #[derive(Clone, Debug)]
        pub struct $name {
            $(pub(crate) $field: record!(@type $kind $type),)*
        }

        impl $name {
            $(record!(@get $(#[$field_doc])* $kind $field: $type);)*
        }
    };
    (@type opt $type:ty) => { Option<$type> };
    (@type list $type:ty) => { Vec<$type> };
    (@type $kind:tt $type:ty) => { $type };
    (@get $(#[$doc:meta])* ref $field:ident: $type:ty) => {
        $(#[$doc])*
        #[must_use]
        pub fn $field(&self) -> &$type { &self.$field }
    };
    (@get $(#[$doc:meta])* opt $field:ident: $type:ty) => {
        $(#[$doc])*
        #[must_use]
        pub fn $field(&self) -> Option<&$type> { self.$field.as_ref() }
    };
    (@get $(#[$doc:meta])* list $field:ident: $type:ty) => {
        $(#[$doc])*
        #[must_use]
        #[allow(clippy::wrong_self_convention)] // `from_columns` is a key of the format
        pub fn $field(&self) -> &[$type] { &self.$field }
    };
    (@get $(#[$doc:meta])* copy $field:ident: $type:ty) => {
        $(#[$doc])*
        #[must_use]
        pub fn $field(&self) -> $type { self.$field }
    };
}

/// Declares an enum whose members have fixed names in documents.
macro_rules! members {
    ($(#[$doc:meta])* $name:ident { $($(#[$member_doc:meta])* $member:ident = $text:literal,)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $($(#[$member_doc])* $member,)*
        }

        impl $name {
            /// The name used in documents.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$member => $text,)*
                }
            }
        }

        impl Member for $name {
            const MEMBERS: &[Self] = &[$(Self::$member,)*];

            fn name(self) -> &'static str {
                self.as_str()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}
