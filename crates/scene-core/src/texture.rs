use serde::{Deserialize, Serialize};

/// Texture payload preserved verbatim from imported GLBs: the encoded
/// image bytes plus their mime type. Kept as raw bytes (not decoded) so
/// round trips are byte-identical and the export path can re-embed them
/// without re-encoding. Attached to `Primitive::Imported` — parametric
/// primitives are generated geometry and use part materials instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextureData {
    /// IANA image mime type, e.g. "image/png", "image/jpeg".
    pub mime: String,
    /// Encoded image bytes exactly as found in the source GLB.
    pub bytes: Vec<u8>,
}
