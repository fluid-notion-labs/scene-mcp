//! COLMAP provider — external-process backend driving the `colmap` CLI.
//!
//! Pipeline: `feature_extractor` → `exhaustive_matcher` /
//! `sequential_matcher` → `mapper`, then parse the COLMAP model from
//! `sparse/<N>`. The binary is resolved from PATH (or an explicit path)
//! at construction; `probe` runs it once to check availability. The
//! vendored source in `vendor/colmap` is a reference only — use
//! distro/conda binaries, never build it.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};
use crate::model::parse_model_dir;
use crate::{Availability, FrameSet, SfmOptions, SfmProvider, SfmResult};

pub struct ColmapProvider {
    /// Path to the `colmap` binary ("colmap" = resolve from PATH).
    pub colmap: PathBuf,
}

impl Default for ColmapProvider {
    fn default() -> Self {
        ColmapProvider::new()
    }
}

impl ColmapProvider {
    pub fn new() -> Self {
        ColmapProvider { colmap: PathBuf::from("colmap") }
    }

    pub fn from_path(colmap: impl Into<PathBuf>) -> Self {
        ColmapProvider { colmap: colmap.into() }
    }

    /// Run a colmap subcommand, capturing output; on failure include the
    /// tail of stderr in the error (COLMAP reports there).
    fn run(&self, stage: &str, args: &[&str]) -> Result<String> {
        let output = Command::new(&self.colmap)
            .args(args)
            .output()
            .map_err(|e| Error::Spawn { program: self.colmap.display().to_string(), source: e })?;
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            let mut tail: Vec<&str> = stderr.lines().collect();
            if tail.is_empty() {
                tail = stdout.lines().collect();
            }
            let tail = tail.iter().rev().take(12).rev().cloned().collect::<Vec<_>>().join("\n");
            return Err(Error::Subprocess {
                stage: stage.to_string(),
                code: output.status.code().unwrap_or(-1),
                stderr_tail: tail,
            });
        }
        tracing::info!(stage, "colmap {} ok", stage);
        Ok(stdout)
    }

    /// Run and let stdout/stderr flow to the parent terminal (for the
    /// mapper, whose progress is useful and long-running).
    fn run_inherit(&self, stage: &str, args: &[&str]) -> Result<()> {
        let status = Command::new(&self.colmap)
            .args(args)
            .status()
            .map_err(|e| Error::Spawn { program: self.colmap.display().to_string(), source: e })?;
        if !status.success() {
            return Err(Error::Subprocess {
                stage: stage.to_string(),
                code: status.code().unwrap_or(-1),
                stderr_tail: "(see terminal output above)".to_string(),
            });
        }
        Ok(())
    }
}

impl SfmProvider for ColmapProvider {
    fn name(&self) -> &'static str {
        "colmap"
    }

    fn probe(&self) -> Availability {
        match Command::new(&self.colmap).arg("-h").output() {
            Ok(output) if output.status.success() => Availability::Available,
            Ok(output) => {
                // Some builds print usage to stdout and exit nonzero for -h.
                let stdout = String::from_utf8_lossy(&output.stdout);
                if stdout.contains("Usage") || stdout.contains("COLMAP") {
                    Availability::Available
                } else {
                    Availability::Missing(format!("{} exited nonzero", self.colmap.display()))
                }
            }
            Err(e) => Availability::Missing(format!("{}: {}", self.colmap.display(), e)),
        }
    }

    fn reconstruct(&self, frames: &FrameSet, opts: &SfmOptions) -> Result<SfmResult> {
        if let Availability::Missing(reason) = self.probe() {
            return Err(Error::Unavailable { provider: self.name(), reason });
        }

        let work = tempfile::TempDir::new()?;
        let db = work.path().join("database.db");
        let sparse = work.path().join("sparse");

        // 1. Feature extraction (SIMPLE_RADIAL by default — parser keeps
        //    the model lossless either way).
        let mut extract = vec![
            "feature_extractor".to_string(),
            "--database_path".to_string(),
            db.to_string_lossy().into_owned(),
            "--image_path".to_string(),
            frames.dir.to_string_lossy().into_owned(),
            "--SiftExtraction.use_gpu".to_string(),
            if opts.use_gpu { "1" } else { "0" }.to_string(),
        ];
        if let Some(max) = opts.max_features {
            extract.push("--ImageReader.max_features".to_string());
            extract.push(max.to_string());
        }
        self.run("feature_extractor", &extract.iter().map(String::as_str).collect::<Vec<_>>())?;

        // 2. Matching.
        let matcher = match opts.matcher {
            crate::MatcherKind::Exhaustive => "exhaustive_matcher",
            crate::MatcherKind::Sequential => "sequential_matcher",
        };
        let match_args = [
            matcher,
            "--database_path",
            &db.to_string_lossy(),
            "--SiftMatching.use_gpu",
            if opts.use_gpu { "1" } else { "0" },
        ];
        self.run(matcher, &match_args)?;

        // 3. Mapping. Long-running: let progress stream to the terminal.
        self.run_inherit("mapper", &["mapper", "--database_path", &db.to_string_lossy(), "--image_path", &frames.dir.to_string_lossy(), "--output_path", &sparse.to_string_lossy()])?;

        // 4. Pick the model with the most registered images (mapper may
        //    produce several sub-models) and parse it.
        let model_dir = best_model_dir(&sparse)?;
        let result = parse_model_dir(&model_dir)?;
        tracing::info!(
            cameras = result.cameras.len(),
            points = result.points.len(),
            "colmap reconstruction parsed"
        );
        Ok(result)
    }

    fn localize(&self, _map: &SfmResult, _images: &[PathBuf]) -> Result<Vec<Option<crate::Camera>>> {
        // COLMAP localization needs a vocabulary tree index plus the
        // feature database of the map — neither is carried by SfmResult.
        // Plan: implement via `vocab_tree_matcher` + `image_registrator`
        // once a map-database handle exists on the trait (or delegate to
        // hloc, the planned localization backend).
        Err(Error::Unsupported(
            "colmap backend does not support localize yet (planned: vocab-tree + image_registrator)".to_string(),
        ))
    }
}

/// Find the sub-directory of `sparse` (0, 1, …) with the most registered
/// images, by parsing each images.bin header.
fn best_model_dir(sparse: &Path) -> Result<PathBuf> {
    let mut best: Option<(usize, PathBuf)> = None;
    let entries = std::fs::read_dir(sparse)
        .map_err(|e| Error::ModelParse(format!("mapper output {}: {e}", sparse.display())))?;
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let images_bin = entry.path().join("images.bin");
        let count = registered_image_count(&images_bin)?;
        if best.as_ref().is_none_or(|(n, _)| count > *n) {
            best = Some((count, entry.path()));
        }
    }
    best.map(|(_, p)| p)
        .ok_or_else(|| Error::ModelParse(format!("no sub-model directories in {}", sparse.display())))
}

/// Count registered images from an images.bin header (either header
/// width).
fn registered_image_count(images_bin: &Path) -> Result<usize> {
    let data = std::fs::read(images_bin)?;
    if data.len() >= 8 {
        let count64 = u64::from_le_bytes(data[..8].try_into().unwrap());
        if count64 > 0 && count64 < (1 << 32) {
            return Ok(count64 as usize);
        }
    }
    if data.len() >= 4 {
        let count32 = u32::from_le_bytes(data[..4].try_into().unwrap());
        if count32 > 0 {
            return Ok(count32 as usize);
        }
    }
    Err(Error::ModelParse(format!("cannot read header of {}", images_bin.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SfmProvider;

    #[test]
    fn probe_missing_binary_reports_missing() {
        let provider = ColmapProvider::from_path("/nonexistent/colmap-binary");
        match provider.probe() {
            Availability::Missing(reason) => assert!(reason.contains("nonexistent"), "{reason}"),
            Availability::Available => panic!("unexpected availability"),
        }
    }

    #[test]
    fn reconstruct_requires_available_binary() {
        let provider = ColmapProvider::from_path("/nonexistent/colmap-binary");
        let dir = tempfile::tempdir().unwrap();
        let frames = FrameSet { dir: dir.path().to_path_buf(), image_names: vec![] };
        match provider.reconstruct(&frames, &SfmOptions::default()) {
            Err(Error::Unavailable { provider: "colmap", .. }) => {}
            other => panic!("expected Unavailable, got {other:?}"),
        }
    }

    #[test]
    fn registered_image_count_reads_both_headers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("images.bin");
        std::fs::write(&path, 7u64.to_le_bytes()).unwrap();
        assert_eq!(registered_image_count(&path).unwrap(), 7);
        std::fs::write(&path, 3u32.to_le_bytes()).unwrap();
        assert_eq!(registered_image_count(&path).unwrap(), 3);
    }
}
