//! Translation orchestration utilities.
//! This module wires subtitle parsing, OpenAI calls and output writing.

use crate::{srt, video};
use anyhow::Result;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tracing::{debug, info, trace};

/// Default number of subtitle lines translated per batch.
pub const DEFAULT_BATCH_SIZE: usize = 50;

/// Extension of the translated subtitle: `Movie.mkv` -> `Movie.por.srt`.
/// "por" is the ISO 639-2 code of Portuguese, which media players (Jellyfin,
/// Plex, Emby...) use to recognise the language of an external subtitle.
pub const OUTPUT_EXTENSION: &str = "por.srt";

/// Path of the translated subtitle for `input` (a video or an English SRT).
pub fn output_path(input: &Path) -> PathBuf {
    input.with_extension(OUTPUT_EXTENSION)
}

/// Default number of batches sent to the translator at the same time.
pub const DEFAULT_JOBS: usize = 4;

/// Represents a single line paired with its SRT index.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexedLine {
    /// SRT index associated with the line.
    pub index: u32,
    /// Text content of the line.
    pub text: String,
}

/// Translates a batch of lines with optional context (e.g., previous lines).
pub trait Translator {
    /// Translate `lines` to the target locale preserving line boundaries.
    fn translate_batch(
        &self,
        summary: &str,
        prev: &[String],
        lines: &[IndexedLine],
        target_locale: &str,
    ) -> Result<Vec<IndexedLine>>;

    /// Build a glossary and summary from a sample of lines.
    fn build_glossary(&self, sample: &[String]) -> Result<String>;
}

pub mod local;
pub mod openai;

/// Process a video file or existing SRT by extracting or reading English
/// subtitles and translating them.
/// This function should output the translated SRT alongside the input file.
/// Batches are translated in waves of `jobs` batches running in parallel threads.
/// A wave is only saved once all of its batches are done, so the partial file
/// always holds a contiguous translated prefix and resuming keeps working.
pub fn process_file(
    input: &Path,
    translator: &(dyn Translator + Sync),
    batch_size: usize,
    jobs: usize,
) -> Result<PathBuf> {
    trace!("process_file input={} jobs={}", input.display(), jobs);
    // Guard against 0 which would make the loop below never advance.
    let jobs = jobs.max(1);
    let batch_size = batch_size.max(1);
    // Detect whether the input is already an SRT file so we skip extraction.
    let is_srt = input
        .extension()
        .map(|e| e.eq_ignore_ascii_case("srt"))
        .unwrap_or(false);
    let (content, temp) = if is_srt {
        info!("reading English subtitles");
        (fs::read_to_string(input)?, None)
    } else {
        info!("extracting English subtitles");
        let extracted = video::extract_english_subtitles(input)?;
        let temp = input.with_file_name(format!(
            "{}_temp_en.srt",
            input.file_stem().unwrap_or_default().to_string_lossy()
        ));
        fs::rename(&extracted, &temp)?;
        (fs::read_to_string(&temp)?, Some(temp))
    };
    let english_blocks = srt::parse(&content)?;

    let mut sample = Vec::new();
    for block in &english_blocks {
        for line in &block.text {
            if sample.len() >= 15 {
                break;
            }
            sample.push(line.clone());
        }
        if sample.len() >= 15 {
            break;
        }
    }
    info!("building glossary from sample");
    let summary = translator.build_glossary(&sample)?;
    info!("glossary built");

    let partial_path = input.with_file_name(format!(
        "{}_partial_translation_pt_br",
        input.file_stem().unwrap_or_default().to_string_lossy()
    ));
    let (mut blocks, mut idx) = load_partial(&english_blocks, &partial_path)?;
    let total = blocks.len();
    if idx > 0 {
        let done = idx * 100 / total;
        info!("resuming at {done}%");
    }

    let summary = &summary;
    let mut last_ms: Option<u128> = None;
    while idx < total {
        // Each range is one batch; the wave runs them all at the same time.
        let ranges: Vec<(usize, usize)> = (0..jobs)
            .map(|job| idx + job * batch_size)
            .filter(|start| *start < total)
            .map(|start| (start, (start + batch_size).min(total)))
            .collect();
        let wave_end = ranges.last().map(|r| r.1).unwrap_or(total);
        info!(
            "translating lines {}-{} of {} in {} parallel batches",
            idx + 1,
            wave_end,
            total,
            ranges.len()
        );
        let start_time = Instant::now();
        let results: Vec<Result<Vec<IndexedLine>>> = std::thread::scope(|scope| {
            let handles: Vec<_> = ranges
                .iter()
                .map(|&(start, end)| {
                    let (history, english) = batch_input(&english_blocks, start, end);
                    scope.spawn(move || {
                        translator.translate_batch(summary, &history, &english, "pt-BR")
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("translation thread panicked"))
                .collect()
        });
        let elapsed = start_time.elapsed().as_millis();
        info!(
            "translated lines {}-{} in {} ms",
            idx + 1,
            wave_end,
            elapsed
        );
        for (&(start, end), result) in ranges.iter().zip(results) {
            let mut map: HashMap<u32, String> =
                result?.into_iter().map(|l| (l.index, l.text)).collect();
            for block in blocks[start..end].iter_mut() {
                if let Some(text) = map.remove(&block.index) {
                    block.text = text.lines().map(|s| s.to_string()).collect();
                }
            }
        }
        idx = wave_end;
        save_partial(&blocks, &partial_path)?;
        if let Some(prev) = last_ms {
            let remaining = total - idx;
            let estimate = estimate_remaining(prev, elapsed, remaining, batch_size * jobs);
            info!("ETA: {}", format_eta(estimate));
        }
        last_ms = Some(elapsed);
        let done = idx * 100 / total;
        info!("completed {done}%");
    }

    let out_path = output_path(input);
    info!("writing output to {}", out_path.display());
    let out_content = srt::format(&blocks);
    fs::write(&out_path, out_content)?;
    if let Some(t) = temp {
        info!("removing temporary file");
        fs::remove_file(t)?;
    }
    if partial_path.exists() {
        info!("removing partial translation {}", partial_path.display());
        fs::remove_file(&partial_path)?;
    }
    info!("wrote {}", out_path.display());
    Ok(out_path)
}

/// Build the input of one batch: the (up to) 4 English lines before it as
/// context, and the batch lines themselves paired with their SRT index.
/// Context comes from the original English lines, not from translations, which
/// is why batches do not need to wait for each other.
fn batch_input(
    english_blocks: &[srt::SrtBlock],
    start: usize,
    end: usize,
) -> (Vec<String>, Vec<IndexedLine>) {
    trace!("batch_input start={} end={}", start, end);
    let history = english_blocks[start.saturating_sub(4)..start]
        .iter()
        .map(|b| b.text.join("\n"))
        .collect();
    let lines = english_blocks[start..end]
        .iter()
        .map(|b| IndexedLine {
            index: b.index,
            text: b.text.join("\n"),
        })
        .collect();
    (history, lines)
}

/// Load an existing partial translation if available.
/// This function should read a JSON file of blocks and compute the resume index.
fn load_partial(original: &[srt::SrtBlock], path: &Path) -> Result<(Vec<srt::SrtBlock>, usize)> {
    trace!("load_partial path={}", path.display());
    if !path.exists() {
        return Ok((original.to_vec(), 0));
    }
    let text = fs::read_to_string(path)?;
    let blocks: Vec<srt::SrtBlock> = serde_json::from_str(&text)?;
    let mut idx = 0;
    while idx < blocks.len() && blocks[idx].text != original[idx].text {
        idx += 1;
    }
    Ok((blocks, idx))
}

/// Save the current translation progress to disk.
/// The way this works is by serializing the blocks to JSON for later resumption.
fn save_partial(blocks: &[srt::SrtBlock], path: &Path) -> Result<()> {
    trace!("save_partial path={}", path.display());
    let text = serde_json::to_string(blocks)?;
    fs::write(path, text)?;
    debug!("saved partial translation to {}", path.display());
    Ok(())
}

/// Estimate remaining time in milliseconds for the translation.
/// The way this works is by averaging `prev_ms` and `curr_ms` and
/// multiplying by the number of batches left.
fn estimate_remaining(prev_ms: u128, curr_ms: u128, remaining: usize, batch: usize) -> u128 {
    trace!(
        "estimate_remaining prev_ms={} curr_ms={} remaining={} batch={}",
        prev_ms,
        curr_ms,
        remaining,
        batch
    );
    let avg = (prev_ms + curr_ms) / 2;
    let batches = (remaining + batch - 1) / batch;
    avg * batches as u128
}

/// Format a duration in milliseconds as "X minute Y seconds".
/// This helper is used to log a readable ETA for the translation loop.
fn format_eta(ms: u128) -> String {
    trace!("format_eta ms={}", ms);
    let total_secs = ms / 1000;
    let minutes = total_secs / 60;
    let seconds = total_secs % 60;
    if minutes > 0 {
        format!(
            "{} minute{} {} second{}",
            minutes,
            if minutes == 1 { "" } else { "s" },
            seconds,
            if seconds == 1 { "" } else { "s" }
        )
    } else {
        format!("{} second{}", seconds, if seconds == 1 { "" } else { "s" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    /// Ensure we can load a partial file and resume from the correct index.
    #[test]
    fn resumes_from_partial() {
        let blocks = vec![
            srt::SrtBlock {
                index: 1,
                start_ms: 0,
                end_ms: 1000,
                text: vec!["a".into()],
            },
            srt::SrtBlock {
                index: 2,
                start_ms: 1000,
                end_ms: 2000,
                text: vec!["b".into()],
            },
        ];
        let dir = tempdir().unwrap();
        let partial = dir.path().join("video_partial_translation_pt_br");
        let mut translated = blocks.clone();
        translated[0].text = vec!["pt:a".into()];
        save_partial(&translated, &partial).unwrap();
        let (loaded, idx) = load_partial(&blocks, &partial).unwrap();
        assert_eq!(idx, 1);
        assert_eq!(loaded[0].text, vec!["pt:a".to_string()]);
    }

    /// Verify the time estimation uses the average of the last two calls and remaining batches.
    #[test]
    fn estimates_remaining_time() {
        let ms = estimate_remaining(1000, 2000, 65, 50);
        assert_eq!(ms, 3000);
    }

    /// Ensure the ETA formatter outputs minutes and seconds.
    #[test]
    fn formats_eta() {
        assert_eq!(format_eta(110_000), "1 minute 50 seconds");
        assert_eq!(format_eta(45_000), "45 seconds");
    }

    /// Ensure we can translate an existing SRT file without extraction.
    #[test]
    fn translates_existing_srt() {
        struct MockTr;
        impl Translator for MockTr {
            /// Pretend to build a glossary by returning a dummy summary.
            fn build_glossary(&self, _sample: &[String]) -> Result<String> {
                Ok("sum".into())
            }

            /// Translate by prefixing each line with `pt:` and keeping index.
            fn translate_batch(
                &self,
                _summary: &str,
                _prev: &[String],
                lines: &[IndexedLine],
                _target_locale: &str,
            ) -> Result<Vec<IndexedLine>> {
                Ok(lines
                    .iter()
                    .map(|l| IndexedLine {
                        index: l.index,
                        text: format!("pt:{}", l.text),
                    })
                    .collect())
            }
        }

        let dir = tempdir().unwrap();
        let path = dir.path().join("orig.srt");
        fs::write(
            &path,
            "1\n00:00:00,000 --> 00:00:01,000\nhello\n\n2\n00:00:01,000 --> 00:00:02,000\nworld\n",
        )
        .unwrap();
        let out = process_file(&path, &MockTr, 50, 1).unwrap();
        assert_eq!(out, dir.path().join("orig.por.srt"));
        let translated = fs::read_to_string(out).unwrap();
        assert!(translated.contains("pt:hello"));
        assert!(translated.contains("pt:world"));
    }

    /// The translated subtitle always ends with `.por.srt`, for videos and SRTs alike.
    #[test]
    fn output_path_ends_with_por_srt() {
        assert_eq!(
            output_path(Path::new("/m/Movie.mkv")),
            Path::new("/m/Movie.por.srt")
        );
        assert_eq!(
            output_path(Path::new("/m/subs.srt")),
            Path::new("/m/subs.por.srt")
        );
        assert_eq!(
            output_path(Path::new("Movie.2020.mp4")),
            Path::new("Movie.2020.por.srt")
        );
    }

    /// Writes an SRT with `count` one-line blocks ("line1", "line2", ...).
    fn write_srt(path: &Path, count: usize) {
        let text: String = (1..=count)
            .map(|i| format!("{i}\n00:00:{i:02},000 --> 00:00:{i:02},500\nline{i}\n\n"))
            .collect();
        fs::write(path, text).unwrap();
    }

    /// Mock that sleeps briefly and records how many calls overlapped, and
    /// the context it received, so we can check real parallelism.
    struct SlowTr {
        running: std::sync::atomic::AtomicUsize,
        max_seen: std::sync::atomic::AtomicUsize,
        fail: bool,
    }
    impl Translator for SlowTr {
        /// Returns a fixed summary.
        fn build_glossary(&self, _sample: &[String]) -> Result<String> {
            Ok("sum".into())
        }

        /// Tracks concurrency, optionally fails, otherwise prefixes with `pt:`.
        fn translate_batch(
            &self,
            _summary: &str,
            prev: &[String],
            lines: &[IndexedLine],
            _target_locale: &str,
        ) -> Result<Vec<IndexedLine>> {
            use std::sync::atomic::Ordering::SeqCst;
            let now = self.running.fetch_add(1, SeqCst) + 1;
            self.max_seen.fetch_max(now, SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(100));
            self.running.fetch_sub(1, SeqCst);
            if self.fail {
                anyhow::bail!("boom");
            }
            // The first batch has no context; later ones get the previous English lines.
            assert_eq!(prev.is_empty(), lines[0].index == 1);
            Ok(lines
                .iter()
                .map(|l| IndexedLine {
                    index: l.index,
                    text: format!("pt:{}", l.text),
                })
                .collect())
        }
    }

    fn slow(fail: bool) -> SlowTr {
        SlowTr {
            running: 0.into(),
            max_seen: 0.into(),
            fail,
        }
    }

    /// Six one-line batches with 3 jobs: calls must overlap (max concurrency
    /// above 1, never above 3) and the output must keep the original order.
    #[test]
    fn translates_batches_in_parallel_keeping_order() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("p.srt");
        write_srt(&path, 6);
        let tr = slow(false);
        let out = process_file(&path, &tr, 1, 3).unwrap();
        let max = tr.max_seen.load(std::sync::atomic::Ordering::SeqCst);
        assert!((2..=3).contains(&max), "max concurrency was {max}");
        let text = fs::read_to_string(out).unwrap();
        let positions: Vec<usize> = (1..=6)
            .map(|i| text.find(&format!("pt:line{i}\n")).unwrap())
            .collect();
        assert!(positions.windows(2).all(|w| w[0] < w[1]));
    }

    /// With jobs=1 nothing may overlap; jobs=0 must not hang and behaves as 1.
    #[test]
    fn single_job_is_sequential_and_zero_jobs_is_safe() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("s.srt");
        write_srt(&path, 3);
        let tr = slow(false);
        process_file(&path, &tr, 1, 0).unwrap();
        assert_eq!(tr.max_seen.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// If one parallel batch fails the whole run reports the error and no
    /// final SRT is written (the user can re-run and resume).
    #[test]
    fn failing_batch_returns_error_and_writes_nothing() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("f.srt");
        write_srt(&path, 4);
        let tr = slow(true);
        assert!(process_file(&path, &tr, 1, 2).is_err());
        assert!(!dir.path().join("f.por.srt").exists());
    }
}
