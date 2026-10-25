//! Recipe parser: `recipe.scene` is a tiny wrapper around JSON — an
//! optional shebang line and `//` comments, then the JSON body. One
//! implementation shared by all loaders (this bin, project load, /api/geo).

use crate::error::RecipeError;
use crate::model::{Recipe, RECIPE_VERSION};
use crate::params;

/// The canonical shebang: the recipe is its own build command. `env -S`
/// splits the arguments; cargo finds the workspace from the recipe's dir.
pub const SHEBANG: &str = "#!/usr/bin/env -S cargo run -q -p scene-recipe --";

/// Parse a recipe from raw file text (shebang and `//` comments allowed).
/// Runs the parameter pre-pass first: the top-level `params` table is
/// evaluated (literals or `="…"` expressions) and `="…"` references
/// throughout the body are substituted with resolved values, so the typed
/// model and every consumer see plain numbers/strings/booleans.
pub fn parse_str(src: &str) -> Result<Recipe, RecipeError> {
    parse_doc(src).map(|doc| doc.recipe)
}

/// A parsed recipe plus its raw, pre-substitution JSON body. Rendering and
/// validation use the typed recipe; write-backs mutate the raw body and
/// print via `canonical_doc`, so `="…"` references in node fields and
/// surface `derive` tables survive round-trips — the params tables stay
/// the single place where values live.
pub struct RecipeDoc {
    pub recipe: Recipe,
    /// Pre-substitution body (comments stripped; not normalized).
    pub raw: serde_json::Value,
}

/// Parse a recipe, keeping both the typed model and the raw body.
pub fn parse_doc(src: &str) -> Result<RecipeDoc, RecipeError> {
    let json = strip(src);
    let mut body: serde_json::Value = serde_json::from_str(&json)?;
    // Version check before the param pass (missing version defaults to
    // current via serde, as before).
    if let Some(found) = body.get("version").and_then(|v| v.as_u64()) {
        if found != RECIPE_VERSION as u64 {
            return Err(RecipeError::UnsupportedVersion {
                found: found as u32,
                supported: RECIPE_VERSION,
            });
        }
    }
    let raw = body.clone();
    params::resolve_body(&mut body)?;
    let recipe: Recipe = serde_json::from_value(body)?;
    Ok(RecipeDoc { recipe, raw })
}

/// Parse a recipe from bytes (file or stdin).
pub fn parse_bytes(bytes: &[u8]) -> Result<Recipe, RecipeError> {
    let src = std::str::from_utf8(bytes)
        .map_err(|e| RecipeError::Parse(format!("recipe is not valid UTF-8: {e}")))?;
    parse_str(src)
}

/// Strip the shebang line (if present) and `//` line comments (string
/// literals are respected), leaving parseable JSON.
fn strip(src: &str) -> String {
    // Shebang: only when the very first line starts with `#!`; drop it but
    // keep the newline so serde_json error line numbers stay accurate.
    let src = if src.starts_with("#!") {
        match src.find('\n') {
            Some(i) => &src[i..], // keep the '\n' itself
            None => "\n",
        }
    } else {
        src
    };

    let mut out = String::with_capacity(src.len());
    let mut chars = src.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                // Skip to end of line (keep the newline itself).
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// Canonical form: shebang line + normalized JSON (sorted keys via
/// serde_json's BTreeMap-backed `Value`, stable field order), suitable for
/// clean git diffs. Round-trips through `parse_str` unchanged.
pub fn canonical(recipe: &Recipe) -> Result<String, RecipeError> {
    let value = serde_json::to_value(recipe)?;
    let body = serde_json::to_string_pretty(&value)?;
    Ok(format!("{SHEBANG}\n{body}\n"))
}

/// Canonical form preserving references: the raw body (node `="…"` refs
/// and surface `derive` tables stay authored) with the `params` table
/// normalized from the typed model. Empty params tables are dropped, like
/// the typed model's serialization. Round-trips through `parse_doc`
/// unchanged, and re-rendering after any params edit resolves the same
/// nodes — the tables are the only place values live.
pub fn canonical_doc(doc: &RecipeDoc) -> Result<String, RecipeError> {
    let mut body = doc.raw.clone();
    if let Some(map) = body.as_object_mut() {
        if doc.recipe.params.is_empty() {
            map.remove("params");
        } else {
            map.insert("params".to_string(), serde_json::to_value(&doc.recipe.params)?);
        }
    }
    let text = serde_json::to_string_pretty(&body)?;
    Ok(format!("{SHEBANG}\n{text}\n"))
}

/// Convenience: parse then canonicalize (parse → print → parse identical).
/// Reference-preserving: see `canonical_doc`.
pub fn canonicalize(src: &str) -> Result<String, RecipeError> {
    let doc = parse_doc(src)?;
    canonical_doc(&doc)
}

/// Generate the JSON Schema for recipe v1 (for editors and `--check`
/// tooling; keeps validation from being hand-rolled field by field).
pub fn schema_json() -> Result<String, RecipeError> {
    let schema = schemars::schema_for!(Recipe);
    Ok(serde_json::to_string_pretty(&schema)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RECIPE_VERSION;

    const SAMPLE: &str = r#"#!/usr/bin/env -S cargo run -q -p scene-recipe --
{
  // a comment with "quotes" and url-ish // text
  "version": 1,
  "surfaces": [
    {
      "id": "lot-lines",
      "kind": "boundary",
      "params": { "segments": [ { "id": "lot", "points": [[0,0],[10,0],[10,8]] } ] },
      "structures": [
        { "type": "group", "id": "shed", "children": [
            { "type": "post", "id": "post-corner", "height": 2.4,
              "transform": { "t": [1, 0, 2] } },
            { "type": "colorbond", "id": "sheet-north", "length": 3.0 }
        ] }
      ]
    }
  ]
}
"#;

    #[test]
    fn parses_shebang_and_comments() {
        let recipe = parse_str(SAMPLE).expect("sample parses");
        assert_eq!(recipe.version, RECIPE_VERSION);
        assert_eq!(recipe.surfaces.len(), 1);
        let surface = &recipe.surfaces[0];
        assert_eq!(surface.id, "lot-lines");
        assert_eq!(surface.structures[0].children.len(), 2);
        assert_eq!(
            surface.structures[0].children[1].params.length,
            Some(3.0)
        );
    }

    #[test]
    fn canonical_round_trip() {
        let recipe = parse_str(SAMPLE).unwrap();
        let canon = canonicalize(SAMPLE).unwrap();
        let again = parse_str(&canon).unwrap();
        assert_eq!(recipe, again);
        // Canonical form is a fixed point.
        let canon2 = canonicalize(&canon).unwrap();
        assert_eq!(canon, canon2);
        assert!(canon.starts_with("#!/usr/bin/env -S cargo run -q -p scene-recipe --\n"));
    }

    #[test]
    fn rejects_wrong_version() {
        let src = r#"{"version": 2, "surfaces": []}"#;
        match parse_str(src) {
            Err(RecipeError::UnsupportedVersion { found, supported }) => {
                assert_eq!(found, 2);
                assert_eq!(supported, RECIPE_VERSION);
            }
            other => panic!("expected UnsupportedVersion, got {other:?}"),
        }
    }

    #[test]
    fn rejects_unknown_type_and_kind() {
        // Unknown node type inside a structure tree.
        let bad_node = r#"{"version":1,"surfaces":[{"id":"x","kind":"boundary",
            "structures":[{"type":"cantilever"}]}]}"#;
        assert!(parse_str(bad_node).is_err());
        // Unknown surface kind.
        let bad_kind = r#"{"version":1,"surfaces":[{"id":"x","kind":"swamp","structures":[]}]}"#;
        assert!(parse_str(bad_kind).is_err());
    }

    #[test]
    fn schema_generates() {
        let schema = schema_json().unwrap();
        assert!(schema.contains("\"surfaces\""));
    }

    const PARAM_SAMPLE: &str = r#"#!/usr/bin/env -S cargo run -q -p scene-recipe --
{
  "version": 1,
  "params": {
    "wall_height": 2.5,
    "overhang": 0.25,
    "cladding_height": "=wall_height + overhang",
    "sheet": "trimdek"
  },
  "surfaces": [
    {
      "id": "lot-lines",
      "kind": "boundary",
      "params": { "segments": [ { "id": "lot", "points": [[0,0],[10,0],[10,8]] } ] },
      "structures": [
        { "type": "post", "id": "post-corner", "height": "=cladding_height",
          "transform": { "t": ["=wall_height / 2", 0, 2] } },
        { "type": "colorbond", "id": "sheet-north", "length": 3.0, "sheet": "=sheet" }
      ]
    }
  ]
}
"#;

    #[test]
    fn params_evaluate_and_substitute() {
        let recipe = parse_str(PARAM_SAMPLE).expect("parses");
        // Table kept verbatim (expressions intact) for round-trip.
        assert_eq!(recipe.params["cladding_height"], "=wall_height + overhang");
        // Node fields resolved to concrete values.
        let post = &recipe.surfaces[0].structures[0];
        assert_eq!(post.params.height, Some(2.75));
        assert_eq!(post.transform.as_ref().unwrap().t, Some([1.25, 0.0, 2.0]));
        let sheet = &recipe.surfaces[0].structures[1];
        assert_eq!(sheet.params.sheet, Some("trimdek".to_string()));
    }

    #[test]
    fn params_canonical_fixed_point() {
        let recipe = parse_str(PARAM_SAMPLE).unwrap();
        let canon = canonicalize(PARAM_SAMPLE).unwrap();
        let again = parse_str(&canon).unwrap();
        assert_eq!(recipe, again);
        let canon2 = canonicalize(&canon).unwrap();
        assert_eq!(canon, canon2);
        // Node fields keep their references — the params table is the
        // single place values live, so edits re-resolve the tree.
        assert!(canon.contains("=wall_height + overhang"));
        assert!(canon.contains("\"height\": \"=cladding_height\""));
    }

    #[test]
    fn canonical_writeback_keeps_refs_live() {
        // Simulates a params edit: mutate the typed table (as the API
        // does), print canonical, reparse — the changed value must
        // re-resolve the node fields.
        let mut doc = parse_doc(PARAM_SAMPLE).unwrap();
        doc.recipe.params["wall_height"] = serde_json::json!(3.0);
        let canon = canonical_doc(&doc).unwrap();
        let again = parse_str(&canon).unwrap();
        let post = &again.surfaces[0].structures[0];
        assert_eq!(post.params.height, Some(3.25));
        assert_eq!(post.transform.as_ref().unwrap().t, Some([1.5, 0.0, 2.0]));
    }

    #[test]
    fn params_unknown_reference_is_a_parse_error() {
        let src = r#"{"version":1,"params":{"h":2.4},"surfaces":[{"id":"x",
            "kind":"boundary","structures":[{"type":"post","height":"=hight"}]}]}"#;
        match parse_str(src) {
            Err(RecipeError::UnknownParam { name, .. }) => assert_eq!(name, "hight"),
            other => panic!("expected UnknownParam, got {other:?}"),
        }
    }

    #[test]
    fn params_without_params_field_still_parses() {
        // The plain sample has no params table; substitution is a no-op.
        assert!(parse_str(SAMPLE).is_ok());
        let schema = schema_json().unwrap();
        assert!(schema.contains("\"params\""));
    }

    const DERIVE_SAMPLE: &str = r#"#!/usr/bin/env -S cargo run -q -p scene-recipe --
{
  "version": 1,
  "params": {
    "wall_height": 2.5,
    "overhang": 0.25
  },
  "surfaces": [
    {
      "id": "lot-lines",
      "kind": "boundary",
      "derive": {
        "cladding_height": "=wall_height + overhang",
        "post_count": "=4"
      },
      "params": { "segments": [ { "id": "lot", "points": [[0,0],[10,0],[10,8]] } ] },
      "structures": [
        { "type": "post", "id": "post-corner", "height": "=cladding_height",
          "transform": { "t": ["=wall_height / 2", 0, "=post_count"] } }
      ]
    }
  ]
}
"#;

    #[test]
    fn surface_derive_flows_to_nodes() {
        let recipe = parse_str(DERIVE_SAMPLE).expect("parses");
        // The surface derive table round-trips verbatim on the typed model.
        let derive = &recipe.surfaces[0].derive;
        assert_eq!(derive["cladding_height"], "=wall_height + overhang");
        // Nodes inside the surface resolve against the extended scope.
        let post = &recipe.surfaces[0].structures[0];
        assert_eq!(post.params.height, Some(2.75));
        assert_eq!(post.transform.as_ref().unwrap().t, Some([1.25, 0.0, 4.0]));
    }

    #[test]
    fn surface_derive_canonical_fixed_point() {
        let recipe = parse_str(DERIVE_SAMPLE).unwrap();
        let canon = canonicalize(DERIVE_SAMPLE).unwrap();
        assert!(canon.contains("=wall_height + overhang"));
        let again = parse_str(&canon).unwrap();
        assert_eq!(recipe, again);
        assert_eq!(canonicalize(&canon).unwrap(), canon);
    }

    #[test]
    fn surface_derive_references_envelope_builtins() {
        let src = r#"{"version":1,
            "envelope": { "voxel": 0.1, "min": [2.0, 0.0, 3.0], "max": [8.0, 3.0, 9.0] },
            "surfaces":[{"id":"x","kind":"boundary",
              "derive":{"w":"=envelope_width / 2"},
              "structures":[{"type":"post","height":"=w"}]}]}"#;
        let recipe = parse_str(src).unwrap();
        assert_eq!(recipe.surfaces[0].structures[0].params.height, Some(3.0));
    }

    #[test]
    fn surface_derive_shadowing_rejected() {
        let src = r#"{"version":1,"params":{"h":2.4},"surfaces":[{"id":"x","kind":"boundary",
            "derive":{"h":"=2"},"structures":[] }]}"#;
        match parse_str(src) {
            Err(RecipeError::ParamShadow { name }) => assert_eq!(name, "h"),
            other => panic!("expected ParamShadow, got {other:?}"),
        }
    }

    #[test]
    fn surface_derive_unknown_outer_reference_rejected() {
        let src = r#"{"version":1,"surfaces":[{"id":"x","kind":"boundary",
            "derive":{"h":"=nope"},"structures":[] }]}"#;
        match parse_str(src) {
            Err(RecipeError::UnknownParam { name, .. }) => assert_eq!(name, "nope"),
            other => panic!("expected UnknownParam, got {other:?}"),
        }
    }

    #[test]
    fn misplaced_derive_rejected() {
        // On a node: would be silently dropped by the typed model.
        let src = r#"{"version":1,"surfaces":[{"id":"x","kind":"boundary",
            "structures":[{"type":"post","derive":{"h":"=2"}}]}]}"#;
        match parse_str(src) {
            Err(RecipeError::MisplacedDerive { path }) => {
                assert!(path.contains("structures[0]"), "path: {path}")
            }
            other => panic!("expected MisplacedDerive, got {other:?}"),
        }
    }

    const ENVELOPE_SAMPLE: &str = r#"#!/usr/bin/env -S cargo run -q -p scene-recipe --
{
  "version": 1,
  "envelope": { "voxel": 0.1, "min": [2.0, 0.0, 3.0], "max": [8.0, 3.0, 9.0] },
  "params": {
    "wall_len": "=envelope_width",
    "post_h": "=envelope_height + 0.25"
  },
  "surfaces": [
    {
      "id": "lot-lines",
      "kind": "boundary",
      "params": { "segments": [ { "id": "lot", "points": [[0,0],[10,0],[10,8]] } ] },
      "structures": [
        { "type": "post", "id": "post-corner", "height": "=envelope_height",
          "transform": { "t": ["=envelope_x0", 0, "=envelope_z0"] } }
      ]
    }
  ]
}
"#;

    #[test]
    fn envelope_builtins_flow_to_params_and_nodes() {
        let recipe = parse_str(ENVELOPE_SAMPLE).expect("parses");
        // Envelope round-trips verbatim on the typed model.
        let env = recipe.envelope.as_ref().unwrap();
        assert_eq!(env.voxel, 0.1);
        assert_eq!(env.min, [2.0, 0.0, 3.0]);
        // Table params derived from built-ins resolve: width 6, height 3.
        let post = &recipe.surfaces[0].structures[0];
        assert_eq!(post.params.height, Some(3.0));
        assert_eq!(post.transform.as_ref().unwrap().t, Some([2.0, 0.0, 3.0]));
    }

    #[test]
    fn envelope_reserved_names_rejected() {
        let src = r#"{"version":1,
            "envelope":{"voxel":0.1,"min":[0,0,0],"max":[1,1,1]},
            "params":{"envelope_width":5},"surfaces":[]}"#;
        match parse_str(src) {
            Err(RecipeError::ReservedParam { name }) => assert_eq!(name, "envelope_width"),
            other => panic!("expected ReservedParam, got {other:?}"),
        }
    }

    #[test]
    fn envelope_canonical_fixed_point() {
        let recipe = parse_str(ENVELOPE_SAMPLE).unwrap();
        let canon = canonicalize(ENVELOPE_SAMPLE).unwrap();
        let again = parse_str(&canon).unwrap();
        assert_eq!(recipe, again);
        assert_eq!(canon, canonicalize(&canon).unwrap());
        assert!(canon.contains("\"voxel\": 0.1"));
        assert!(canon.contains("=envelope_width"));
    }

    #[test]
    fn envelope_validation_rejects_inverted_box() {
        let src = r#"{"version":1,
            "envelope":{"voxel":0.1,"min":[1,0,0],"max":[0,1,1]},"surfaces":[]}"#;
        let recipe = parse_str(src).unwrap();
        let errors = crate::check::validate(&recipe);
        assert!(errors.iter().any(|e| e.contains("min.x")), "errors: {errors:?}");
    }
}
