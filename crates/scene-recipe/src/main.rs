//! scene-recipe bin — executes a `recipe.scene` runfile: parse → validate
//! → render into a fresh scene → GLB (atomic rename). The recipe is its
//! own build command via the shebang.
//!
//! Flags: `--print` canonical normalized recipe, `--check` validate +
//! summary (no writes), `--schema` JSON Schema, `--out FILE` override the
//! GLB destination (default: sibling of the recipe file). `--refresh`
//! (force geo refetch, no cache) is accepted for compatibility; there is
//! no cache yet, so it's a no-op.

use std::io::Read;
use std::path::{Path, PathBuf};

use scene_core::Scene;
use scene_recipe::{check, parse, render};

fn usage() -> String {
    "usage:
  scene-recipe <recipe.scene> [--out FILE] [--print] [--check] [--schema] [--refresh]
  scene-recipe - <recipe text on stdin> [--print] [--check] [--schema]

  default    render to a fresh scene, write <recipe-dir>/<stem>.glb
             (atomic rename; override with --out)
  --print    canonical normalized recipe to stdout (no build)
  --check    validate; exit 1 with all problems listed (no build)
  --schema   JSON Schema for recipe v1"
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
    let flags = ["--print", "--check", "--schema", "--refresh"];
    let out_override = args.iter().position(|a| a == "--out").and_then(|i| args.get(i + 1).map(|s| s.to_string()));
    // Everything that is neither a flag nor the --out value is positional.
    let mut skip_next = false;
    let positional: Vec<&String> = args
        .iter()
        .filter(|a| {
            if skip_next {
                skip_next = false;
                return false;
            }
            if a.as_str() == "--out" {
                skip_next = true;
                return false;
            }
            !flags.contains(&a.as_str())
        })
        .collect();
    let has = |f: &str| args.iter().any(|a| a == f);

    if positional.len() > 1 || positional.is_empty() && !flags.iter().any(|f| has(f)) {
        return Err(usage().into());
    }
    if has("--schema") {
        println!("{}", parse::schema_json()?);
        return Ok(());
    }

    let src_path: Option<PathBuf> = positional.first().map(|p| {
        if p.as_str() == "-" {
            PathBuf::from("-")
        } else {
            PathBuf::from(p.as_str())
        }
    });
    let src = match &src_path {
        Some(p) if p.as_os_str() == "-" => {
            let mut buf = String::new();
            std::io::stdin().read_to_string(&mut buf)?;
            buf
        }
        Some(p) => std::fs::read_to_string(p)?,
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
    if !errors.is_empty() {
        return Err(scene_recipe::RecipeError::Validation { errors }.into());
    }

    // Render into a fresh scene, then write the GLB atomically.
    let mut scene = Scene::new();
    let report = render::render(&recipe, &mut scene)?;
    for w in &report.warnings {
        eprintln!("warning: {w}");
    }

    let out: PathBuf = match out_override {
        Some(o) => PathBuf::from(o),
        None => match &src_path {
            Some(p) if p.as_os_str() != "-" => p.with_extension("glb"),
            _ => PathBuf::from("out.glb"),
        },
    };
    let bytes = scene_gltf::export_glb_bytes(&scene)?;
    write_atomic(&out, &bytes)?;

    println!(
        "{}: {} surfaces, {} nodes, {} boundaries, {} joins ({} bytes)",
        out.display(),
        report.surfaces,
        report.nodes,
        report.boundaries,
        report.joins,
        bytes.len()
    );
    Ok(())
}

/// Write to a temp file next to the target, then rename, so a crash never
/// leaves a half-written GLB (same pattern as scene-api's project writes).
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("glb.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

fn count_nodes(nodes: &[scene_recipe::model::Node]) -> usize {
    nodes.iter().map(|n| 1 + count_nodes(&n.children)).sum()
}
