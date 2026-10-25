//! Recipe parameters: a top-level `params` table whose values may be
//! literals (numbers, strings, booleans) or `=`-prefixed expressions
//! referencing other parameters with arithmetic. After evaluation, the
//! resolved table substitutes into the recipe body: any string value that
//! starts with `=` is replaced by the parameter value it evaluates to.
//!
//! The substitution happens on the raw JSON before typed deserialization,
//! so every consumer (bin, scene-api, MCP) sees plain values — the typed
//! model stays literal. Expressions live only in the authored file; the
//! top-level `params` table round-trips verbatim (its entries keep their
//! expressions in `--print` output), which keeps canonical form a fixed
//! point: once node refs are substituted, re-parsing is a no-op.
//!
//! Expression grammar (recursive descent, f64 arithmetic):
//!
//! ```text
//! expr   := term (('+' | '-') term)*
//! term   := factor (('*' | '/') factor)*
//! factor := '-' factor | '(' expr ')' | NUMBER | IDENT
//! ```
//!
//! `IDENT` is `[A-Za-z_][A-Za-z0-9_]*` — use snake_case parameter names
//! (kebab-case would clash with the minus operator). A string that is
//! exactly one identifier passes the parameter's value through as-is
//! (string or boolean parameters); any arithmetic requires numeric
//! parameters. `=` as a value prefix is reserved by the format.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{Map, Number, Value};

use crate::error::RecipeError;

/// One parameter as a consumer UI sees it: the resolved value plus the
/// authored metadata (slider bounds, chooser options) when present.
#[derive(Debug, Clone, Serialize)]
pub struct ParamInfo {
    pub name: String,
    /// Resolved value (expressions already evaluated).
    pub value: Value,
    /// The authored `"=…"` expression, when the entry is derived.
    pub expr: Option<String>,
    /// Slider bounds (numeric entries with metadata).
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    /// Chooser options (enum entries with metadata).
    pub options: Option<Vec<Value>>,
    pub label: Option<String>,
    pub unit: Option<String>,
}

/// The raw top-level parameter table as authored (expressions intact).
pub type ParamTable = Map<String, Value>;

/// Built-in parameter names derived from the envelope. Exposed to the
/// params table and node fields automatically — the envelope is the
/// source of the recipe's "first params". Reserved: the authored table
/// may not define names with this prefix.
pub fn envelope_builtins(envelope: &crate::model::Envelope) -> HashMap<String, Value> {
    let mut m = HashMap::new();
    let num = |v: f32| {
        Number::from_f64(v as f64).map(Value::Number).unwrap_or(Value::Null)
    };
    m.insert("envelope_voxel".to_string(), num(envelope.voxel));
    for (i, axis) in ["x", "y", "z"].iter().enumerate() {
        m.insert(format!("envelope_{axis}0"), num(envelope.min[i]));
        m.insert(format!("envelope_{axis}1"), num(envelope.max[i]));
    }
    m.insert(
        "envelope_width".to_string(),
        num(envelope.max[0] - envelope.min[0]),
    );
    m.insert(
        "envelope_depth".to_string(),
        num(envelope.max[2] - envelope.min[2]),
    );
    m.insert(
        "envelope_height".to_string(),
        num(envelope.max[1] - envelope.min[1]),
    );
    m
}

/// Read the top-level `envelope` object from the recipe body without
/// removing it (the typed model round-trips it verbatim).
fn peek_envelope(body: &Value) -> Option<crate::model::Envelope> {
    serde_json::from_value(body.get("envelope").cloned()?).ok()
}

/// Reserve check: authored params may not shadow built-in envelope names.
fn reject_builtins(table: &ParamTable) -> Result<(), RecipeError> {
    for name in table.keys() {
        if name.starts_with("envelope_") {
            return Err(RecipeError::ReservedParam { name: name.clone() });
        }
    }
    Ok(())
}

/// Extract and remove the top-level `params` object from the recipe body.
/// Returns an empty table when absent.
pub fn take_table(body: &mut Value) -> ParamTable {
    match body {
        Value::Object(map) => map
            .remove("params")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default(),
        _ => Map::new(),
    }
}

/// Evaluate the parameter table: resolve `=` expressions (which may
/// reference other parameters, including derived ones) into concrete
/// values. Detects unknown references and cycles.
pub fn evaluate(table: &ParamTable) -> Result<HashMap<String, Value>, RecipeError> {
    validate_entries(table)?;
    let mut ev = Evaluator { table, memo: HashMap::new(), visiting: Vec::new() };
    let mut out = HashMap::new();
    for name in table.keys() {
        out.insert(name.clone(), ev.resolve(name)?);
    }
    Ok(out)
}

/// Describe the table for consumer UIs: resolved values in authored
/// order, with expression and slider/chooser metadata extracted.
pub fn describe(table: &ParamTable) -> Result<Vec<ParamInfo>, RecipeError> {
    let values = evaluate(table)?;
    let mut out = Vec::new();
    for (name, raw) in table {
        let (value_raw, meta) = match raw {
            Value::Object(m) => (m.get("value"), Some(m)),
            other => (Some(other), None),
        };
        let expr = match value_raw {
            Some(Value::String(s)) if s.starts_with('=') && s.len() > 1 => Some(s.clone()),
            _ => None,
        };
        let num = |m: &Map<String, Value>, k: &str| m.get(k).and_then(Value::as_f64);
        let str_field = |m: &Map<String, Value>, k: &str| {
            m.get(k).and_then(Value::as_str).map(str::to_string)
        };
        out.push(ParamInfo {
            name: name.clone(),
            value: values[name].clone(),
            expr,
            min: meta.and_then(|m| num(m, "min")),
            max: meta.and_then(|m| num(m, "max")),
            step: meta.and_then(|m| num(m, "step")),
            options: meta
                .and_then(|m| m.get("options"))
                .and_then(Value::as_array)
                .cloned(),
            label: meta.and_then(|m| str_field(m, "label")),
            unit: meta.and_then(|m| str_field(m, "unit")),
        });
    }
    Ok(out)
}

/// Structural validation of authored entries: scalars, `="…"` strings,
/// or metadata objects `{value, min?, max?, step?, options?, label?, unit?}`.
fn validate_entries(table: &ParamTable) -> Result<(), RecipeError> {
    for (name, raw) in table {
        match raw {
            Value::String(s) if s.starts_with('=') && s.len() > 1 => {}
            v if v.is_number() || v.is_string() || v.is_boolean() => {}
            Value::Object(m) => {
                if !m.contains_key("value") {
                    return Err(RecipeError::BadParamMeta {
                        name: name.clone(),
                        reason: "metadata entries need a 'value'".into(),
                    });
                }
                match m.get("value") {
                    Some(Value::String(s)) if s.starts_with('=') && s.len() > 1 => {}
                    Some(v) if v.is_number() || v.is_string() || v.is_boolean() => {}
                    _ => {
                        return Err(RecipeError::BadParamMeta {
                            name: name.clone(),
                            reason: "'value' must be a scalar or \"=…\" expression".into(),
                        })
                    }
                }
                for key in ["min", "max", "step"] {
                    if let Some(v) = m.get(key) {
                        if !v.is_number() {
                            return Err(RecipeError::BadParamMeta {
                                name: name.clone(),
                                reason: format!("'{key}' must be a number"),
                            });
                        }
                    }
                }
                if let Some(step) = m.get("step").and_then(Value::as_f64) {
                    if step <= 0.0 {
                        return Err(RecipeError::BadParamMeta {
                            name: name.clone(),
                            reason: "'step' must be positive".into(),
                        });
                    }
                }
                if let Some(opts) = m.get("options") {
                    let ok = opts
                        .as_array()
                        .is_some_and(|a| a.iter().all(|v| v.is_number() || v.is_string() || v.is_boolean()));
                    if !ok {
                        return Err(RecipeError::BadParamMeta {
                            name: name.clone(),
                            reason: "'options' must be an array of scalars".into(),
                        });
                    }
                }
                for key in ["label", "unit"] {
                    if let Some(v) = m.get(key) {
                        if !v.is_string() {
                            return Err(RecipeError::BadParamMeta {
                                name: name.clone(),
                                reason: format!("'{key}' must be a string"),
                            });
                        }
                    }
                }
            }
            _ => {
                return Err(RecipeError::BadParamMeta {
                    name: name.clone(),
                    reason: "params must be scalars, \"=…\" expressions, or {value, ...} metadata".into(),
                })
            }
        }
    }
    Ok(())
}

/// Substitute resolved parameters into the recipe body in place: every
/// string value starting with `=` (other than inside the top-level
/// `params` object, which the caller removed) is replaced by the value it
/// evaluates to. Arrays and objects are walked elementwise; the walk skips
/// keys named `params` only at the root (surface/node-level `params`
/// objects are substituted too).
pub fn substitute(body: &mut Value, resolved: &HashMap<String, Value>) -> Result<(), RecipeError> {
    walk(body, resolved, 0)
}

fn walk(value: &mut Value, resolved: &HashMap<String, Value>, depth: usize) -> Result<(), RecipeError> {
    match value {
        Value::String(s) if s.starts_with('=') && s.len() > 1 => {
            *value = eval_ref(s, resolved)?;
        }
        Value::Array(items) => {
            for item in items {
                walk(item, resolved, depth)?;
            }
        }
        Value::Object(map) => {
            // The top-level `params` object is removed before substitution
            // (take_table), so every object walked here — including
            // surface/node-level `params` — is fair game for references.
            for (_key, item) in map.iter_mut() {
                walk(item, resolved, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Evaluate one `=...` reference string against the resolved table.
fn eval_ref(expr: &str, resolved: &HashMap<String, Value>) -> Result<Value, RecipeError> {
    let inner = &expr[1..];
    let trimmed = inner.trim();
    // Bare identifier: pass the parameter's value through unchanged.
    if let Some(name) = bare_ident(trimmed) {
        return resolved.get(name).cloned().ok_or_else(|| RecipeError::UnknownParam {
            name: name.to_string(),
            expr: expr.to_string(),
        });
    }
    let mut parser = ExprParser {
        chars: trimmed.chars().peekable(),
        lookup: &mut |name: &str| {
            resolved
                .get(name)
                .cloned()
                .ok_or_else(|| RecipeError::UnknownParam {
                    name: name.to_string(),
                    expr: expr.to_string(),
                })
        },
        expr,
    };
    let n = parser.expr()?;
    parser.expect_end()?;
    Number::from_f64(n)
        .map(Value::Number)
        .ok_or_else(|| RecipeError::ParamExpression {
            expr: expr.to_string(),
            reason: "result is not a finite number".to_string(),
        })
}

/// If the whole string is a single identifier, return it.
fn bare_ident(s: &str) -> Option<&str> {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return None,
    }
    for c in chars {
        if !(c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
    }
    Some(s)
}

struct Evaluator<'a> {
    table: &'a ParamTable,
    memo: HashMap<String, Value>,
    visiting: Vec<String>,
}

impl<'a> Evaluator<'a> {
    fn resolve(&mut self, name: &str) -> Result<Value, RecipeError> {
        if let Some(v) = self.memo.get(name) {
            return Ok(v.clone());
        }
        if self.visiting.iter().any(|n| n == name) {
            let mut chain = self.visiting.clone();
            chain.push(name.to_string());
            let start = chain.iter().position(|n| n == name).unwrap_or(0);
            return Err(RecipeError::ParamCycle(chain[start..].join(" → ")));
        }
        let raw = self
            .table
            .get(name)
            .ok_or_else(|| RecipeError::UnknownParam { name: name.to_string(), expr: name.to_string() })?
            .clone();
        self.visiting.push(name.to_string());
        // Metadata entries ({value, min, max, ...}) evaluate their inner
        // value; the surrounding object is presentation, not data.
        let inner = raw.get("value").unwrap_or(&raw);
        let result = match inner {
            Value::String(s) if s.starts_with('=') && s.len() > 1 => self.eval_expr(s.as_str()),
            other => Ok(other.clone()),
        };
        self.visiting.pop();
        let value = result?;
        self.memo.insert(name.to_string(), value.clone());
        Ok(value)
    }

    /// Evaluate one `="…"` expression with lazy lookup into this
    /// evaluator: referenced parameters are resolved on demand (which is
    /// what makes derived-parameter chains and cycle detection work).
    fn eval_expr(&mut self, expr: &str) -> Result<Value, RecipeError> {
        let trimmed = expr[1..].trim();
        if let Some(name) = bare_ident(trimmed) {
            return self.resolve(name);
        }
        let mut parser = ExprParser {
            chars: trimmed.chars().peekable(),
            lookup: &mut |name: &str| self.resolve(name),
            expr,
        };
        let n = parser.expr()?;
        parser.expect_end()?;
        Number::from_f64(n)
            .map(Value::Number)
            .ok_or_else(|| RecipeError::ParamExpression {
                expr: expr.to_string(),
                reason: "result is not a finite number".to_string(),
            })
    }
}

struct ExprParser<'a, L>
where
    L: FnMut(&str) -> Result<Value, RecipeError>,
{
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    lookup: L,
    expr: &'a str,
}

impl<'a, L> ExprParser<'a, L>
where
    L: FnMut(&str) -> Result<Value, RecipeError>,
{
    fn expr(&mut self) -> Result<f64, RecipeError> {
        let mut acc = self.term()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('+') => {
                    self.next();
                    acc += self.term()?;
                }
                Some('-') => {
                    self.next();
                    acc -= self.term()?;
                }
                _ => return Ok(acc),
            }
        }
    }

    fn term(&mut self) -> Result<f64, RecipeError> {
        let mut acc = self.factor()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some('*') => {
                    self.next();
                    acc *= self.factor()?;
                }
                Some('/') => {
                    self.next();
                    acc /= self.factor()?;
                }
                _ => return Ok(acc),
            }
        }
    }

    fn factor(&mut self) -> Result<f64, RecipeError> {
        self.skip_ws();
        match self.peek() {
            Some('-') => {
                self.next();
                Ok(-self.factor()?)
            }
            Some('+') => {
                self.next();
                self.factor()
            }
            Some('(') => {
                self.next();
                let n = self.expr()?;
                self.skip_ws();
                if self.peek() != Some(&')') {
                    return Err(self.err("expected ')'"));
                }
                self.next();
                Ok(n)
            }
            Some(c) if c.is_ascii_digit() || *c == '.' => self.number(),
            Some(c) if c.is_ascii_alphabetic() || *c == '_' => self.ident_value(),
            _ => Err(self.err("expected a number, parameter or '('")),
        }
    }

    fn number(&mut self) -> Result<f64, RecipeError> {
        let mut s = String::new();
        let mut dot = false;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || (*c == '.' && !dot) {
                if *c == '.' {
                    dot = true;
                }
                s.push(*c);
                self.next();
            } else {
                break;
            }
        }
        s.parse::<f64>()
            .map_err(|_| self.err(&format!("bad number '{s}'")))
    }

    fn ident_value(&mut self) -> Result<f64, RecipeError> {
        let name = self
            .ident()
            .ok_or_else(|| self.err("expected identifier"))?
            .clone();
        let value = (self.lookup)(&name)?;
        value.as_f64().ok_or_else(|| RecipeError::ParamExpression {
            expr: self.expr.to_string(),
            reason: format!("'{name}' is not a number (arithmetic needs numeric parameters)"),
        })
    }

    fn ident(&mut self) -> Option<String> {
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if s.is_empty() && (c.is_ascii_alphabetic() || *c == '_')
                || !s.is_empty() && (c.is_ascii_alphanumeric() || *c == '_')
            {
                s.push(*c);
                self.next();
            } else {
                break;
            }
        }
        if s.is_empty() { None } else { Some(s) }
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.next();
        }
    }

    fn peek(&mut self) -> Option<&char> {
        self.chars.peek()
    }

    fn next(&mut self) -> Option<char> {
        self.chars.next()
    }

    fn expect_end(&mut self) -> Result<(), RecipeError> {
        self.skip_ws();
        if self.peek().is_some() {
            return Err(self.err("unexpected trailing characters"));
        }
        Ok(())
    }

    fn err(&self, reason: &str) -> RecipeError {
        RecipeError::ParamExpression { expr: format!("={}", self.expr), reason: reason.to_string() }
    }
}

/// Convenience for tests and tools: evaluate then substitute in one call,
/// returning the resolved values. The raw table is re-inserted into the
/// body afterwards (verbatim, expressions intact) so the typed `Recipe`
/// round-trips it.
pub fn resolve_body(body: &mut Value) -> Result<HashMap<String, Value>, RecipeError> {
    let table = take_table(body);
    // Built-in envelope params are in scope for table expressions and
    // node references alike; authored entries may not shadow them.
    let builtins = peek_envelope(body).map(|e| envelope_builtins(&e));
    if builtins.is_some() {
        reject_builtins(&table)?;
    }
    let mut full = table.clone();
    if let Some(b) = builtins {
        for (k, v) in b {
            full.insert(k, v);
        }
    }
    let resolved = evaluate(&full)?;
    // Surfaces are held out of the top-level substitution: their `=`
    // references may name surface-local derive entries, which only exist
    // once each surface's scope is extended (see resolve_surfaces).
    let surfaces = body.as_object_mut().and_then(|m| m.remove("surfaces"));
    substitute(body, &resolved)?;
    if let Some(mut surfaces) = surfaces {
        resolve_surfaces(&mut surfaces, &resolved)?;
        if let Some(map) = body.as_object_mut() {
            map.insert("surfaces".to_string(), surfaces);
        }
    }
    if let Some(map) = body.as_object_mut() {
        map.insert("params".to_string(), Value::Object(table));
    }
    Ok(resolved)
}

/// Surface-scoped derived parameters: each surface may carry a `derive`
/// table whose entries are evaluated against the outer scope (top-level
/// params + envelope built-ins) and kept in scope for the surface's whole
/// subtree. Derive tables extend the scope — shadowing an outer name is
/// an error. Each table round-trips verbatim (substitution skips it, the
/// typed model carries it), so canonical form stays a fixed point.
fn resolve_surfaces(surfaces: &mut Value, parent: &HashMap<String, Value>) -> Result<(), RecipeError> {
    let Some(arr) = surfaces.as_array_mut() else {
        return Ok(());
    };
    for (i, surface) in arr.iter_mut().enumerate() {
        let path = format!("$.surfaces[{i}]");
        let Some(obj) = surface.as_object_mut() else {
            continue;
        };
        // Placement check before pulling the table out: only the surface
        // object itself may carry `derive` — anything nested would be
        // silently dropped by the typed model.
        for (k, v) in obj.iter() {
            if k != "derive" {
                reject_nested_derive(v, &format!("{path}.{k}"))?;
            }
        }
        let table = obj.remove("derive").and_then(|v| v.as_object().cloned()).unwrap_or_default();
        // Derive entries extend — never shadow — the outer scope.
        for name in table.keys() {
            if parent.contains_key(name) {
                return Err(RecipeError::ParamShadow { name: name.clone() });
            }
        }
        let mut full = Map::new();
        for (k, v) in parent {
            full.insert(k.clone(), v.clone());
        }
        for (k, v) in table.clone() {
            full.insert(k, v);
        }
        let resolved = evaluate(&full)?;
        // Substitute the subtree (derive table held out, like the
        // top-level params table), then put the verbatim table back.
        let mut wrapper = Value::Object(std::mem::take(obj));
        substitute(&mut wrapper, &resolved)?;
        match wrapper {
            Value::Object(map) => {
                *obj = map;
            }
            _ => unreachable!("substitute preserves object roots"),
        }
        if !table.is_empty() {
            obj.insert("derive".to_string(), Value::Object(table));
        }
    }
    Ok(())
}

/// Reject any `derive` key below the surface level (node objects, params
/// payloads, …) — those would be lost by deserialization.
fn reject_nested_derive(value: &Value, path: &str) -> Result<(), RecipeError> {
    match value {
        Value::Object(map) => {
            if map.contains_key("derive") {
                return Err(RecipeError::MisplacedDerive { path: path.to_string() });
            }
            for (k, v) in map {
                reject_nested_derive(v, &format!("{path}.{k}"))?;
            }
        }
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                reject_nested_derive(v, &format!("{path}[{i}]"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn resolved_table(v: Value) -> HashMap<String, Value> {
        let table = v.as_object().unwrap().clone();
        evaluate(&table).unwrap()
    }

    #[test]
    fn literals_pass_through() {
        let r = resolved_table(json!({
            "wall_height": 2.4,
            "profile": "custom-orb",
            "hidden": false
        }));
        assert_eq!(r["wall_height"].as_f64().unwrap(), 2.4);
        assert_eq!(r["profile"].as_str().unwrap(), "custom-orb");
        assert_eq!(r["hidden"].as_bool().unwrap(), false);
    }

    #[test]
    fn derived_params_chain() {
        let r = resolved_table(json!({
            "wall_height": 2.4,
            "overhang": 0.2,
            "cladding_height": "=wall_height + overhang",
            "roof_height": "=cladding_height * 2 - 0.1"
        }));
        assert_eq!(r["cladding_height"].as_f64().unwrap(), 2.6);
        assert!((r["roof_height"].as_f64().unwrap() - 5.1).abs() < 1e-9);
    }

    #[test]
    fn arithmetic_forms() {
        let r = resolved_table(json!({
            "a": 10.0,
            "neg": "=-a",
            "paren": "=-(a + 2) / 3",
            "prec": "=2 + 3 * 4"
        }));
        assert_eq!(r["neg"].as_f64().unwrap(), -10.0);
        assert_eq!(r["paren"].as_f64().unwrap(), -4.0);
        assert_eq!(r["prec"].as_f64().unwrap(), 14.0);
    }

    #[test]
    fn bare_ident_passthrough_string() {
        let r = resolved_table(json!({ "profile": "trimdek", "sheet": "=profile" }));
        assert_eq!(r["sheet"].as_str().unwrap(), "trimdek");
    }

    #[test]
    fn metadata_entry_resolves_inner_value() {
        let table = json!({
            "wall_height": { "value": 2.5, "min": 1.5, "max": 4.0, "step": 0.1, "label": "Wall height" },
            "cladding": { "value": "=wall_height + 0.3" },
            "sheet": { "value": "custom-orb", "options": ["custom-orb", "trimdek"] }
        })
        .as_object()
        .unwrap()
        .clone();
        let r = evaluate(&table).unwrap();
        assert_eq!(r["wall_height"].as_f64().unwrap(), 2.5);
        assert_eq!(r["cladding"].as_f64().unwrap(), 2.8);
        assert_eq!(r["sheet"].as_str().unwrap(), "custom-orb");

        let infos = describe(&table).unwrap();
        let wh = infos.iter().find(|p| p.name == "wall_height").unwrap();
        assert_eq!(wh.min, Some(1.5));
        assert_eq!(wh.max, Some(4.0));
        assert_eq!(wh.step, Some(0.1));
        assert_eq!(wh.label.as_deref(), Some("Wall height"));
        assert!(wh.expr.is_none());
        let cl = infos.iter().find(|p| p.name == "cladding").unwrap();
        assert_eq!(cl.expr.as_deref(), Some("=wall_height + 0.3"));
        assert_eq!(cl.value.as_f64().unwrap(), 2.8);
        let sh = infos.iter().find(|p| p.name == "sheet").unwrap();
        assert_eq!(sh.options.as_ref().unwrap().len(), 2);
        // Deterministic (sorted) order — matches canonical form.
        assert_eq!(infos.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
                   vec!["cladding", "sheet", "wall_height"]);
    }

    #[test]
    fn bad_metadata_rejected() {
        for bad in [
            json!({ "x": { "min": 0.0 } }),                      // missing value
            json!({ "x": { "value": [1, 2] } }),                // non-scalar value
            json!({ "x": { "value": 1.0, "min": "a" } }),     // non-numeric bound
            json!({ "x": { "value": 1.0, "step": 0.0 } }),     // zero step
            json!({ "x": { "value": 1.0, "options": "a" } }), // options not array
            json!({ "x": { "value": 1.0, "label": 3 } }),      // non-string label
            json!({ "x": [1, 2] }),                             // array entry
        ] {
            let table = bad.as_object().unwrap().clone();
            assert!(matches!(evaluate(&table), Err(RecipeError::BadParamMeta { .. })),
                    "expected BadParamMeta for {bad}");
        }
    }

    #[test]
    fn unknown_param_rejected() {
        let table = json!({ "x": "=nope" }).as_object().unwrap().clone();
        match evaluate(&table) {
            Err(RecipeError::UnknownParam { name, .. }) => assert_eq!(name, "nope"),
            other => panic!("expected UnknownParam, got {other:?}"),
        }
    }

    #[test]
    fn cycle_rejected() {
        let table = json!({ "a": "=b + 1", "b": "=a + 1" }).as_object().unwrap().clone();
        match evaluate(&table) {
            Err(RecipeError::ParamCycle(chain)) => {
                assert!(chain.contains("a") && chain.contains("b"));
            }
            other => panic!("expected ParamCycle, got {other:?}"),
        }
    }

    #[test]
    fn bad_syntax_rejected() {
        let table = json!({ "x": "=1 +" }).as_object().unwrap().clone();
        assert!(matches!(evaluate(&table), Err(RecipeError::ParamExpression { .. })));
        let table = json!({ "x": "=1 2" }).as_object().unwrap().clone();
        assert!(matches!(evaluate(&table), Err(RecipeError::ParamExpression { .. })));
    }

    #[test]
    fn arithmetic_on_string_rejected() {
        let table = json!({ "profile": "trimdek", "x": "=profile + 1" })
            .as_object()
            .unwrap()
            .clone();
        assert!(matches!(evaluate(&table), Err(RecipeError::ParamExpression { .. })));
    }

    #[test]
    fn substitute_walks_and_replaces() {
        let mut body = json!({
            "surfaces": [
                { "params": { "segments": [ { "points": [[0, 0], ["=lot_w", 0]] } ] },
                  "structures": [
                    { "type": "wall", "length": "=lot_w", "params": { "sheet": "=profile" },
                      "transform": { "t": ["=lot_w / 2", 0, "=lot_d"] },
                      "children": [ { "type": "post", "height": "=wall_height" } ] }
                  ] }
            ]
        });
        let resolved = resolved_table(json!({
            "lot_w": 10.0, "lot_d": 8.0, "wall_height": 2.4, "profile": "trimdek"
        }));
        substitute(&mut body, &resolved).unwrap();
        let wall = &body["surfaces"][0]["structures"][0];
        assert_eq!(wall["length"].as_f64().unwrap(), 10.0);
        assert_eq!(wall["params"]["sheet"].as_str().unwrap(), "trimdek");
        assert_eq!(wall["transform"]["t"][0].as_f64().unwrap(), 5.0);
        assert_eq!(wall["transform"]["t"][2].as_f64().unwrap(), 8.0);
        assert_eq!(wall["children"][0]["height"].as_f64().unwrap(), 2.4);
        // surface-level params substituted too
        let seg = &body["surfaces"][0]["params"]["segments"][0];
        assert_eq!(seg["points"][1][0].as_f64().unwrap(), 10.0);
    }

    #[test]
    fn substitute_reports_unknown() {
        let mut body = json!({ "structures": [ { "height": "=missing" } ] });
        let err = substitute(&mut body, &HashMap::new()).unwrap_err();
        assert!(matches!(err, RecipeError::UnknownParam { .. }));
    }

    #[test]
    fn plain_strings_not_touched() {
        // Non-`=`-prefixed strings pass through unchanged...
        let mut body = json!({ "note": "a = b in a label", "id": "wall-north" });
        substitute(&mut body, &HashMap::new()).unwrap();
        assert_eq!(body["note"].as_str().unwrap(), "a = b in a label");
        // ...while an unparsable `=` string is an error.
        let mut bad = json!({ "note": "=1 +" });
        assert!(substitute(&mut bad, &HashMap::new()).is_err());
    }

    #[test]
    fn take_table_removes_top_level_params() {
        let mut body = json!({ "params": { "a": 1 }, "surfaces": [] });
        let table = take_table(&mut body);
        assert_eq!(table.len(), 1);
        assert!(body.as_object().unwrap().get("params").is_none());
    }
}
