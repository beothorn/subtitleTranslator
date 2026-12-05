//! Folder scanning with a persistent cache.
//! It finds videos without a translated `.srt` next to them and hands each one
//! to a callback. The cache remembers what was already handled (by path, size
//! and modification time) so the next scan skips those files without running
//! ffprobe/ffmpeg on them again. It is meant for "run on demand" use, e.g. a
//! container that scans a media folder every time it is started.

use crate::translate::output_path;
use crate::video::NO_ENGLISH_SUBTITLES;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use tracing::{debug, error, info, trace, warn};

/// File extensions we treat as videos during a scan.
const VIDEO_EXTENSIONS: [&str; 6] = ["mkv", "mp4", "m4v", "avi", "mov", "webm"];

/// What happened to a file the last time we processed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Status {
    Done,
    NoEnglish,
}

/// Cache entry: the file fingerprint when it was processed and the outcome.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    size: u64,
    mtime: u64,
    status: Status,
}

/// How many files each outcome had in one scan.
#[derive(Debug, Default, PartialEq)]
pub struct ScanSummary {
    pub translated: usize,
    pub skipped: usize,
    pub failed: usize,
}

/// Scan `root` recursively and call `handle` for each video that still needs
/// a subtitle. `handle` returns Ok when the `.srt` was written.
/// Pay attention: failures other than "no English subtitles" are NOT cached,
/// so a temporary problem (server down) is retried on the next scan.
pub fn scan(
    root: &Path,
    cache_path: &Path,
    mut handle: impl FnMut(&Path) -> Result<()>,
) -> Result<ScanSummary> {
    trace!(
        "scan root={} cache={}",
        root.display(),
        cache_path.display()
    );
    let mut cache = load_cache(cache_path);
    let mut videos = Vec::new();
    find_videos(root, &mut videos)?;
    videos.sort();
    info!(count = videos.len(), "videos found");
    let mut summary = ScanSummary::default();
    for video in videos {
        let fingerprint = fingerprint(&video)?;
        let key = video.display().to_string();
        let cached = cache.get(&key);
        let unchanged = cached.map(|e| (e.size, e.mtime)) == Some(fingerprint);
        if unchanged || output_path(&video).exists() {
            debug!("skipping {key}: cached or already has a .por.srt");
            summary.skipped += 1;
            continue;
        }
        info!("translating {key}");
        let (size, mtime) = fingerprint;
        let status = match handle(&video) {
            Ok(()) => Status::Done,
            Err(e) if e.to_string().contains(NO_ENGLISH_SUBTITLES) => {
                warn!("{key}: no English subtitles, will not retry unless the file changes");
                Status::NoEnglish
            }
            Err(e) => {
                error!("{key} failed, it will be retried on the next scan: {e:#}");
                summary.failed += 1;
                continue;
            }
        };
        if status == Status::Done {
            summary.translated += 1;
        }
        cache.insert(
            key,
            Entry {
                size,
                mtime,
                status,
            },
        );
        save_cache(cache_path, &cache)?;
    }
    info!(?summary, "scan finished");
    Ok(summary)
}

/// Collect every video file under `dir` (recursively) into `out`.
fn find_videos(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    trace!("find_videos dir={}", dir.display());
    let entries = fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?;
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            find_videos(&path, out)?;
            continue;
        }
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
        let is_video = ext.is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.as_str()));
        if is_video {
            out.push(path);
        }
    }
    Ok(())
}

/// Size and modification time (seconds) used to notice a file was replaced.
fn fingerprint(path: &Path) -> Result<(u64, u64)> {
    trace!("fingerprint path={}", path.display());
    let meta = fs::metadata(path)?;
    let secs = meta.modified()?.duration_since(UNIX_EPOCH)?.as_secs();
    Ok((meta.len(), secs))
}

/// Read the cache file. A missing or corrupt cache is not fatal: we just
/// start from an empty one (worst case some files are processed again).
fn load_cache(path: &Path) -> BTreeMap<String, Entry> {
    trace!("load_cache path={}", path.display());
    let Ok(text) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        warn!("ignoring corrupt cache {}: {e}", path.display());
        BTreeMap::new()
    })
}

/// Write the cache file, creating its folder when needed.
fn save_cache(path: &Path, cache: &BTreeMap<String, Entry>) -> Result<()> {
    trace!("save_cache path={}", path.display());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, serde_json::to_string_pretty(cache)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use tempfile::tempdir;

    /// Creates an empty file (and its folders) to stand in for a video.
    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    /// Real scenario: the first scan translates every video (also in subfolders),
    /// ignores non-videos and files that already have a .por.srt; a second scan
    /// does nothing because the cache remembers the work.
    #[test]
    fn scans_once_then_uses_cache() {
        let dir = tempdir().unwrap();
        let media = dir.path().join("media");
        touch(&media.join("a.mkv"));
        touch(&media.join("sub/b.MP4"));
        touch(&media.join("c.mkv"));
        touch(&media.join("c.por.srt"));
        touch(&media.join("notes.txt"));
        let cache = dir.path().join("cache/c.json");
        let mut seen = Vec::new();
        let first = scan(&media, &cache, |p| {
            seen.push(p.file_name().unwrap().to_string_lossy().to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, vec!["a.mkv", "b.MP4"]);
        assert_eq!((first.translated, first.skipped), (2, 1));
        let second = scan(&media, &cache, |_| panic!("must not run again")).unwrap();
        assert_eq!((second.translated, second.skipped), (0, 3));
    }

    /// A changed file (different size) is processed again even if it was cached.
    #[test]
    fn changed_file_is_reprocessed() {
        let dir = tempdir().unwrap();
        let video = dir.path().join("a.mkv");
        touch(&video);
        let cache = dir.path().join("cache.json");
        scan(dir.path(), &cache, |_| Ok(())).unwrap();
        fs::write(&video, b"longer content").unwrap();
        let mut calls = 0;
        scan(dir.path(), &cache, |_| {
            calls += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 1);
    }

    /// Videos without English subtitles are cached (not probed forever), but
    /// other failures are retried on the next scan and do not stop the scan.
    #[test]
    fn caches_no_english_but_retries_other_failures() {
        let dir = tempdir().unwrap();
        touch(&dir.path().join("a_noeng.mkv"));
        touch(&dir.path().join("b_broken.mkv"));
        touch(&dir.path().join("c_ok.mkv"));
        let cache = dir.path().join("cache.json");
        let run = |calls: &mut Vec<String>| {
            scan(dir.path(), &cache, |p| {
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                calls.push(name.clone());
                match name.as_str() {
                    "a_noeng.mkv" => Err(anyhow!("no english subtitles found")),
                    "b_broken.mkv" => Err(anyhow!("server down")),
                    _ => Ok(()),
                }
            })
            .unwrap()
        };
        let mut first_calls = Vec::new();
        let first = run(&mut first_calls);
        assert_eq!(first_calls.len(), 3);
        assert_eq!((first.translated, first.failed), (1, 1));
        let mut second_calls = Vec::new();
        run(&mut second_calls);
        assert_eq!(second_calls, vec!["b_broken.mkv"]);
    }

    /// A corrupt cache file must not break the scan: we start from scratch.
    #[test]
    fn corrupt_cache_is_ignored() {
        let dir = tempdir().unwrap();
        touch(&dir.path().join("a.mkv"));
        let cache = dir.path().join("cache.json");
        fs::write(&cache, "{not json").unwrap();
        let summary = scan(dir.path(), &cache, |_| Ok(())).unwrap();
        assert_eq!(summary.translated, 1);
    }

    /// Scanning a folder that does not exist is a clear error.
    #[test]
    fn missing_folder_is_an_error() {
        let dir = tempdir().unwrap();
        let err = scan(&dir.path().join("nope"), &dir.path().join("c.json"), |_| {
            Ok(())
        });
        assert!(err.is_err());
    }
}
