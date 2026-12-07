//! Buildinfo provenance shared by the build and publication tools.

use std::fmt;

use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};

use crate::Blake3Hash;

/// The latest supported buildinfo format, which records overlay content evidence.
pub const BUILDINFO_FORMAT: u32 = 4;

/// The content identity of an overlay recipe repository.
///
/// This is local provenance, not proof of a clean VCS commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OverlayIdentity {
    /// Content of a recipe repository tree.
    Tree {
        /// The tree digest.
        blake3: Blake3Hash,
    },
    /// Content identified by a materialized snapshot.
    Snapshot {
        /// The snapshot digest.
        blake3: Blake3Hash,
    },
}

impl OverlayIdentity {
    /// Reads an optional overlay identity when the field is present. A
    /// containing record should default the absent field to `None`.
    ///
    /// # Errors
    ///
    /// Rejects `null` and any value that is not an overlay identity.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Self>, D::Error> {
        struct OverlayObject;

        impl<'de> Visitor<'de> for OverlayObject {
            type Value = OverlayIdentity;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an overlay identity object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                OverlayIdentity::deserialize(MapAccessDeserializer::new(map))
            }
        }

        // An internally tagged enum can also deserialize a positional sequence.
        deserializer.deserialize_map(OverlayObject).map(Some)
    }
}
