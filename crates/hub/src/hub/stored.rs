//! Closed sets that `db/schema.sql` stores as text.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};

/// Declares an enum, `ALL` and the stored name of each variant from one list, so that none of them
/// can leave a variant out.
macro_rules! stored_text {
    ($(#[$meta:meta])* $name:ident { $($(#[$variant_meta:meta])* $variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($(#[$variant_meta])* $variant),+
        }

        impl $name {
            pub(crate) const ALL: [Self; [$(Self::$variant),+].len()] = [$(Self::$variant),+];

            /// The text the database stores and the API serves.
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                let text = value.as_str()?;
                Self::ALL
                    .into_iter()
                    .find(|variant| variant.as_str() == text)
                    .ok_or_else(|| {
                        FromSqlError::Other(concat!("Unknown stored ", stringify!($name)).into())
                    })
            }
        }

        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(self.as_str().into())
            }
        }
    };
}

stored_text! {
    /// `members.status`.
    MemberStatus {
        WaitingRole => "waiting_role",
        Waiting => "waiting",
        Working => "working",
        Offline => "offline",
        Removed => "removed",
    }
}

stored_text! {
    /// `messages.kind`.
    MessageKind {
        Chat => "chat",
        Event => "event",
        /// Legacy: nothing writes it, but older room history holds it.
        Handoff => "handoff",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names in the `CHECK (<column> IN (...))` of `table` in the current schema.
    fn allowed(table: &str, column: &str) -> Vec<&'static str> {
        let schema = include_str!("../../../../db/schema.sql");
        let (_, table) = schema
            .split_once(&format!("CREATE TABLE {table} ("))
            .unwrap();
        let (_, names) = table.split_once(&format!("CHECK ({column} IN (")).unwrap();
        let (names, _) = names.split_once(')').unwrap();
        names
            .split(',')
            .map(|name| name.trim().trim_matches('\''))
            .collect()
    }

    #[test]
    fn each_enum_holds_exactly_what_its_column_allows() {
        assert_eq!(
            MemberStatus::ALL.map(MemberStatus::as_str).to_vec(),
            allowed("members", "status")
        );
        assert_eq!(
            MessageKind::ALL.map(MessageKind::as_str).to_vec(),
            allowed("messages", "kind")
        );
    }
}
