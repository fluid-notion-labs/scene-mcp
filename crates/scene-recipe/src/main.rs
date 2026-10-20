//! scene-recipe bin — executes a `recipe.scene` runfile.
//!
//! Task-1 surface (format only): parse, `--print` canonical form,
//! `--check` validation, `--schema` JSON Schema. The default build
//! (render → GLB, atomic rename) lands with tasks 2 & 4; `--refresh` and
//! drift reporting come with the geo surfaces (task 2.6).

use std::io::Read;
use std::path::Path;

use scene_recipe::{check, parse};

fn usage() -> String {
    "usage:
  scene-recipe <recipe.scene> [--print] [--check] [--schema]
  scene-recipe - <recipe text on stdin> [--print] [--check] [--schema]

  (default: render to GLB — not yet implemented, tasks 2/4)
  --print   canonical normalized recipe to stdout
  --check   validate; exit 1 with all problems listed
  --schema  JSON Schema for recipe v1"
        .into()
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flags = ["--print", "--check", "--schema"];
    let positional: Vec<&String> = args
        .iter()
        .filter(|a| !flags.contains(&a.as_str()))
        .collect();
    let has = |f: &str| args.iter().any(|a| a == f);

    if positional.len() > 1 || (!flags.iter().any(|f| has(f)) && !positional.is_empty()) {
        return Err(usage().into());
    }
    if has("--schema") {
        println!("{}", parse::schema_json()?);
        return Ok(());
    }

    let src = match positional.first() {
        Some(path) if path.as_str() == "-" => {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf)?;
            buf
        }
        Some(path) => std::fs::read_to_string(Path::new(path))?,
        None => return Err(usage().into()),
    };

    if has("--print") {
        println!("{}", parse::canonicalize(&src)?);
        return Ok(());
    }

    let recipe = parse::parse_str(&src)?;
    let errors = check::validate(&recipe);
    if has("--check") {
        if errors.is_empty() {
            let surfaces = recipe.surfaces.len();
            let nodes: usize = recipe.surfaces.iter().map(|s| count_nodes(&s.structures)).sum();
            println!("ok: {surfaces} surfaces, {nodes} nodes");
            return Ok(());
        }
        for e in &errors {
            eprintln!("  - {e}");
        }
        std::process::exit(1);
    }

    if errors.is_empty() {
        println!(
            "ok: {} surfaces (render to GLB not yet implemented — see --check/--print)",
            recipe.surfaces.len()
        );
    } else {
        return Err(scene_recipe::RecipeError::Validation { errors }.into());
    }
    Ok(())
}

fn count_nodes(nodes: &[scene_recipe::model::Node]) -> usize {
    nodes.iter().map(|n| 1 + count_nodes(&n.children)).sum()
}
