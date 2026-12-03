# Task number
0016
# What client asked
Translate batches in parallel to speed up translation.
# Technical solution
`process_file` runs waves of `jobs` batches in `std::thread::scope` threads. The context of a batch is the 4 previous English lines (`batch_input`), which does not depend on other batches. Results are applied in order and the partial file is saved after each wave, so it stays a contiguous prefix and resume is unchanged. `Translator` must be `Sync`. New `--jobs` CLI option (default 4); 0 is treated as 1.
# What changed
- parallel waves in `process_file`; `load_partial` no longer returns history
- ETA uses `batch_size * jobs` as the effective batch
- `--jobs` option, README, tests (parallelism, order, jobs=0/1, failure)
# Notes
A wave waits for its slowest batch. A failed batch aborts the run; progress up to the last finished wave stays in the partial file.
