# dev-sweep

A fast, synchronous Rust CLI tool to scan for JavaScript/TypeScript projects, measure heavy build and dependency directories (`node_modules`, `.next`, `dist`, `.turbo`), sort them heaviest-first, and safely clean them via an interactive terminal checklist.

## Features

- **Fast smart traversal:** Uses `walkdir` (`filter_entry`) to skip descending into `node_modules`, `.git`, `.next`, `dist`, and `.turbo` while locating `package.json` roots.
- **Parallel disk usage calculation:** Uses `rayon` across CPU cores to compute combined sizes without following symlinks.
- **Project name resolution:** Reads `name` from `package.json` via `serde_json`, falling back to the project folder name if missing or invalid.
- **Last-modified age:** Tracks the newest modification timestamp across `package.json` and detected build/dependency folders.
- **Safety-first interactive cleanup:**
  - `--dry-run` defaults to `true` so nothing is deleted unless you explicitly pass `--dry-run=false`.
  - Interactive `dialoguer::MultiSelect` checklist sorted heaviest-to-lightest, plus a confirmation prompt before permanent deletion.
  - Gracefully prints a read-only summary table when run in a non-interactive terminal.

## Requirements

- Rust toolchain (`rustc` / `cargo` 1.83+)

## Installation & Build

Clone the repository and build or install locally:

```zsh
git clone <your-repo-url>
cd dev-sweep
cargo build --release
```

Or install the binary into `~/.cargo/bin`:

```zsh
cargo install --path .
```

## Usage

```zsh
# Scan current directory in safe dry-run mode (default)
cargo run --release

# Scan a specific workspace directory in dry-run mode
cargo run --release -- --path ~/Desktop/Codes

# Enable live deletion (still prompts for checklist selection + confirmation)
cargo run --release -- --path ~/Desktop/Codes --dry-run=false
```

### CLI Options

| Flag | Default | Description |
| :--- | :--- | :--- |
| `-p, --path <PATH>` | `.` | Target directory to scan for JS/TS projects |
| `--dry-run [<DRY_RUN>]` | `true` | Preview deletions without removing files (`true` or `false`) |
| `-h, --help` | — | Print help |
| `-V, --version` | — | Print version |

## Tech Stack

- [`clap`](https://crates.io/crates/clap) (`derive`) — CLI argument parsing
- [`walkdir`](https://crates.io/crates/walkdir) — Recursive directory traversal with `filter_entry` pruning
- [`serde`](https://crates.io/crates/serde) & [`serde_json`](https://crates.io/crates/serde_json) — `package.json` parsing
- [`rayon`](https://crates.io/crates/rayon) — Parallel size calculation
- [`dialoguer`](https://crates.io/crates/dialoguer) & [`console`](https://crates.io/crates/console) — Interactive multi-select checklist and styled terminal output

## Development

```zsh
cargo test
cargo clippy -- -D warnings
```

## License

[MIT](LICENSE)
