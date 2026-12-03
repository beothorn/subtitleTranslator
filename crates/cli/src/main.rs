//! Binary entry point for the subtitle extractor.

use anyhow::Result;
use clap::{Parser, ValueEnum};
use std::path::{Path, PathBuf};
use subtra_core::scan::scan;
use subtra_core::translate::{
    local::LocalTranslator, openai::OpenAiTranslator, process_file, Translator, DEFAULT_BATCH_SIZE,
    DEFAULT_JOBS,
};
use subtra_core::video::extract_english_subtitles;
use tracing_subscriber::EnvFilter;

/// Which engine translates the subtitles.
#[derive(Clone, Copy, ValueEnum)]
enum Backend {
    /// Local LibreTranslate-compatible server; no key and no internet needed.
    Offline,
    /// OpenAI API; needs a key.
    Openai,
}

/// Command line options for the binary.
#[derive(Parser)]
struct Cli {
    /// When true we only extract the English subtitles from the input file.
    #[arg(long)]
    onlyextract: bool,

    /// Enable verbose debug and trace logs.
    #[arg(long)]
    debug: bool,

    /// Number of subtitle lines to translate per batch.
    #[arg(long, default_value_t = DEFAULT_BATCH_SIZE)]
    batch_size: usize,

    /// Number of batches translated in parallel.
    #[arg(long, default_value_t = DEFAULT_JOBS)]
    jobs: usize,

    /// Translation engine. Offline is the default.
    #[arg(long, value_enum, default_value_t = Backend::Offline)]
    backend: Backend,

    /// URL of the offline translation server. Falls back to OFFLINE_URL,
    /// then to http://127.0.0.1:5000.
    #[arg(long)]
    offline_url: Option<String>,

    /// OpenAI API key (only for --backend openai). Falls back to OPENAI_API_KEY.
    #[arg(long)]
    api_key: Option<String>,

    /// OpenAI model name (only for --backend openai). Falls back to OPENAI_MODEL,
    /// then to gpt-5-nano.
    #[arg(long)]
    model: Option<String>,

    /// Scan this folder recursively and translate every video that has no
    /// .srt next to it. Already handled files are remembered in the cache.
    #[arg(long, conflicts_with = "input")]
    scan: Option<PathBuf>,

    /// Cache file used by --scan. Defaults to .subtra_cache.json inside the scanned folder.
    #[arg(long, requires = "scan")]
    cache: Option<PathBuf>,

    /// Path to the video or SRT file we want to process.
    #[arg(required_unless_present = "scan")]
    input: Option<PathBuf>,
}

/// Build the translator chosen on the command line.
/// OpenAI-only options are ignored for the offline backend and vice versa.
fn build_translator(cli: &Cli) -> Result<Box<dyn Translator + Sync>> {
    match cli.backend {
        Backend::Offline => Ok(Box::new(LocalTranslator::new(cli.offline_url.clone())?)),
        Backend::Openai => Ok(Box::new(OpenAiTranslator::new(
            cli.api_key.clone(),
            cli.model.clone(),
        )?)),
    }
}

/// Translate every pending video under `root`, using the cache to skip work.
fn run_scan(cli: &Cli, root: &Path) -> Result<()> {
    let cache = cli
        .cache
        .clone()
        .unwrap_or_else(|| root.join(".subtra_cache.json"));
    let translator = build_translator(cli)?;
    scan(root, &cache, |video| {
        process_file(video, translator.as_ref(), cli.batch_size, cli.jobs).map(|_| ())
    })?;
    Ok(())
}

/// Application entry point which parses CLI args and performs actions.
/// This function should initialize logging and delegate to the core library.
fn main() -> Result<()> {
    let cli = Cli::parse();
    let filter = if cli.debug {
        EnvFilter::default()
            .add_directive("subtra=trace".parse().unwrap())
            .add_directive("subtra_core=trace".parse().unwrap())
            .add_directive("info".parse().unwrap())
    } else {
        EnvFilter::default()
            .add_directive("subtra=info".parse().unwrap())
            .add_directive("subtra_core=info".parse().unwrap())
            .add_directive("warn".parse().unwrap())
    };
    tracing_subscriber::fmt().with_env_filter(filter).init();
    if let Some(root) = &cli.scan {
        return run_scan(&cli, root);
    }
    let input = cli
        .input
        .as_ref()
        .expect("clap requires input without --scan");
    if cli.onlyextract {
        extract_english_subtitles(input)?;
        return Ok(());
    }
    let translator = build_translator(&cli)?;
    process_file(input, translator.as_ref(), cli.batch_size, cli.jobs)?;
    Ok(())
}
