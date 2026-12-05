use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use clap::Parser;
use console::style;
use dialoguer::{theme::ColorfulTheme, Confirm, MultiSelect};
use rayon::prelude::*;
use serde::Deserialize;
use walkdir::{DirEntry, WalkDir};

/// Sibling directories treated as heavy build/dependency artifacts.
const TARGET_DIRS: &[&str] = &["node_modules", ".next", "dist", ".turbo"];

/// Directories skipped while searching for `package.json` project roots.
const SKIP_WALK_DIRS: &[&str] = &["node_modules", ".git", ".next", "dist", ".turbo"];

/// Fast CLI tool to find and clean heavy JS/TS build & dependency directories.
#[derive(Parser, Debug)]
#[command(name = "dev-sweep", version, about)]
struct Cli {
    /// Target directory to scan for JS/TS projects
    #[arg(short, long, default_value = ".")]
    path: PathBuf,

    /// Preview deletions without removing files (defaults to true for safety; pass --dry-run=false to delete)
    #[arg(
        long,
        default_value_t = true,
        num_args = 0..=1,
        default_missing_value = "true",
        action = clap::ArgAction::Set
    )]
    dry_run: bool,
}

/// Minimal representation of `package.json` for extracting the project name.
#[derive(Deserialize)]
struct PackageJson {
    name: Option<String>,
}

/// Discovered JS/TS project along with its cleanable heavy directories.
#[derive(Debug, Clone)]
struct ProjectEntry {
    name: String,
    project_dir: PathBuf,
    heavy_dirs: Vec<HeavyDir>,
    total_bytes: u64,
    last_modified: Option<SystemTime>,
}

/// Individual heavy directory belonging to a project.
#[derive(Debug, Clone)]
struct HeavyDir {
    label: &'static str,
    path: PathBuf,
    bytes: u64,
}

fn main() {
    let cli = Cli::parse();

    if !cli.path.exists() {
        eprintln!(
            "{} Path does not exist: {}",
            style("error:").red().bold(),
            cli.path.display()
        );
        std::process::exit(1);
    }

    if !cli.path.is_dir() {
        eprintln!(
            "{} Path is not a directory: {}",
            style("error:").red().bold(),
            cli.path.display()
        );
        std::process::exit(1);
    }

    println!(
        "{} Scanning {} ...",
        style("dev-sweep").cyan().bold(),
        style(cli.path.display()).underlined()
    );

    let package_files = find_package_json_files(&cli.path);
    if package_files.is_empty() {
        println!("No JavaScript/TypeScript projects found.");
        return;
    }

    let mut projects: Vec<ProjectEntry> = package_files
        .par_iter()
        .filter_map(|pkg_path| inspect_project(pkg_path))
        .collect();

    if projects.is_empty() {
        println!(
            "Scanned {} project(s), but none have heavy build/dependency folders ({}).",
            package_files.len(),
            TARGET_DIRS.join(", ")
        );
        return;
    }

    // Sort heaviest to lightest so the biggest disk hogs appear at the top.
    projects.sort_by(|a, b| b.total_bytes.cmp(&a.total_bytes));

    let total_reclaimable: u64 = projects.iter().map(|p| p.total_bytes).sum();
    let mode_badge = if cli.dry_run {
        style("[DRY RUN]").yellow().bold()
    } else {
        style("[LIVE DELETE]").red().bold()
    };

    println!(
        "{} Found {} project(s) with {} reclaimable across {}.\n",
        mode_badge,
        style(projects.len()).bold(),
        style(format_bytes(total_reclaimable)).green().bold(),
        TARGET_DIRS.join(", ")
    );

    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        print_project_table(&projects);
        println!(
            "\n{}",
            style("Non-interactive terminal detected; skipping interactive checklist.").dim()
        );
        return;
    }

    run_interactive_sweep(&projects, cli.dry_run);
}

/// Returns true if `entry` is a nested directory we should avoid descending into.
fn is_ignored_dir(entry: &DirEntry) -> bool {
    if entry.depth() == 0 || !entry.file_type().is_dir() {
        return false;
    }
    entry
        .file_name()
        .to_str()
        .is_some_and(|name| SKIP_WALK_DIRS.contains(&name))
}

/// Recursively finds `package.json` files under `root`, skipping ignored directories.
fn find_package_json_files(root: &Path) -> Vec<PathBuf> {
    WalkDir::new(root)
        .into_iter()
        .filter_entry(|entry| !is_ignored_dir(entry))
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_file() && entry.file_name() == "package.json")
        .map(|entry| entry.into_path())
        .collect()
}

/// Reads project metadata and measures any sibling heavy directories.
fn inspect_project(package_json_path: &Path) -> Option<ProjectEntry> {
    let project_dir = package_json_path.parent()?;

    let mut heavy_dirs = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut latest_mtime = fs::metadata(package_json_path)
        .and_then(|m| m.modified())
        .ok();

    for &dir_name in TARGET_DIRS {
        let candidate = project_dir.join(dir_name);
        if !candidate.is_dir() {
            continue;
        }

        let dir_mtime = fs::metadata(&candidate).and_then(|m| m.modified()).ok();
        latest_mtime = newest_time(latest_mtime, dir_mtime);

        let bytes = calculate_dir_size(&candidate);
        total_bytes = total_bytes.saturating_add(bytes);
        heavy_dirs.push(HeavyDir {
            label: dir_name,
            path: candidate,
            bytes,
        });
    }

    if heavy_dirs.is_empty() {
        return None;
    }

    let name = parse_project_name(package_json_path, project_dir);

    Some(ProjectEntry {
        name,
        project_dir: project_dir.to_path_buf(),
        heavy_dirs,
        total_bytes,
        last_modified: latest_mtime,
    })
}

/// Parses `name` from `package.json`, falling back to the project folder name.
fn parse_project_name(package_json_path: &Path, project_dir: &Path) -> String {
    let fallback = || {
        project_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| project_dir.display().to_string())
    };

    let Ok(contents) = fs::read_to_string(package_json_path) else {
        return fallback();
    };

    match serde_json::from_str::<PackageJson>(&contents) {
        Ok(pkg) => pkg
            .name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(fallback),
        Err(_) => fallback(),
    }
}

/// Sums byte sizes of all files inside `dir` without following symlinks.
fn calculate_dir_size(dir: &Path) -> u64 {
    WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| entry.metadata().ok())
        .map(|meta| meta.len())
        .sum()
}

/// Returns the more recent of two optional timestamps.
fn newest_time(a: Option<SystemTime>, b: Option<SystemTime>) -> Option<SystemTime> {
    match (a, b) {
        (Some(t1), Some(t2)) => Some(t1.max(t2)),
        (Some(t), None) | (None, Some(t)) => Some(t),
        (None, None) => None,
    }
}

/// Formats a byte count into human-readable B, KB, MB, or GB.
fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;

    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

/// Formats a past `SystemTime` as a compact relative age (e.g. `3d ago`).
fn format_relative_age(time: Option<SystemTime>) -> String {
    let Some(t) = time else {
        return "unknown".to_string();
    };
    let Ok(elapsed) = SystemTime::now().duration_since(t) else {
        return "just now".to_string();
    };
    format_duration_ago(elapsed)
}

fn format_duration_ago(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    if secs < 60 {
        return "just now".to_string();
    }
    let mins = secs / 60;
    if mins < 60 {
        return format!("{mins}m ago");
    }
    let hours = mins / 60;
    if hours < 24 {
        return format!("{hours}h ago");
    }
    let days = hours / 24;
    if days < 30 {
        return format!("{days}d ago");
    }
    let months = days / 30;
    if months < 12 {
        return format!("{months}mo ago");
    }
    let years = days / 365;
    format!("{years}y ago")
}

/// Formats a single project entry for display in tables and selection prompts.
fn format_project_line(project: &ProjectEntry) -> String {
    let labels: Vec<&str> = project.heavy_dirs.iter().map(|d| d.label).collect();
    let age = format_relative_age(project.last_modified);
    format!(
        "{:<24} {:>10}  [{}]  ({:>8})  {}",
        project.name,
        format_bytes(project.total_bytes),
        labels.join(", "),
        age,
        project.project_dir.display()
    )
}

fn print_project_table(projects: &[ProjectEntry]) {
    for project in projects {
        println!("  {}", format_project_line(project));
    }
}

fn run_interactive_sweep(projects: &[ProjectEntry], dry_run: bool) {
    let items: Vec<String> = projects.iter().map(format_project_line).collect();

    let selection = MultiSelect::with_theme(&ColorfulTheme::default())
        .with_prompt("Select projects to clean (Space to toggle, Enter to confirm, Esc to cancel)")
        .items(&items)
        .interact_opt();

    let selected_indices = match selection {
        Ok(Some(indices)) if !indices.is_empty() => indices,
        Ok(_) => {
            println!("No projects selected. Nothing touched.");
            return;
        }
        Err(err) => {
            eprintln!("{} Prompt failed: {}", style("error:").red().bold(), err);
            std::process::exit(1);
        }
    };

    let selected_bytes: u64 = selected_indices
        .iter()
        .map(|&idx| projects[idx].total_bytes)
        .sum();
    let selected_dir_count: usize = selected_indices
        .iter()
        .map(|&idx| projects[idx].heavy_dirs.len())
        .sum();

    if dry_run {
        println!(
            "\n{} Would delete {} folder(s) totaling {}:",
            style("[DRY RUN]").yellow().bold(),
            selected_dir_count,
            style(format_bytes(selected_bytes)).green().bold()
        );
        for &idx in &selected_indices {
            for dir in &projects[idx].heavy_dirs {
                println!(
                    "  {} {} ({})",
                    style("would remove").yellow(),
                    dir.path.display(),
                    format_bytes(dir.bytes)
                );
            }
        }
        println!(
            "\nRe-run with {} when you are ready to delete.",
            style("--dry-run=false").cyan()
        );
        return;
    }

    let confirmed = Confirm::with_theme(&ColorfulTheme::default())
        .with_prompt(format!(
            "Permanently delete {} folder(s) ({})?",
            selected_dir_count,
            format_bytes(selected_bytes)
        ))
        .default(false)
        .interact()
        .unwrap_or(false);

    if !confirmed {
        println!("Deletion cancelled.");
        return;
    }

    let mut freed_bytes: u64 = 0;
    let mut removed_count: usize = 0;

    for &idx in &selected_indices {
        for dir in &projects[idx].heavy_dirs {
            match fs::remove_dir_all(&dir.path) {
                Ok(()) => {
                    freed_bytes = freed_bytes.saturating_add(dir.bytes);
                    removed_count += 1;
                    println!(
                        "  {} {} ({})",
                        style("removed").green().bold(),
                        dir.path.display(),
                        format_bytes(dir.bytes)
                    );
                }
                Err(err) => {
                    eprintln!(
                        "  {} Failed to remove {}: {}",
                        style("error:").red().bold(),
                        dir.path.display(),
                        err
                    );
                }
            }
        }
    }

    println!(
        "\nDone! Removed {} folder(s) and freed {}.",
        removed_count,
        style(format_bytes(freed_bytes)).green().bold()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("dev_sweep_{label}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn formats_bytes_across_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.00 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn formats_durations_compactly() {
        assert_eq!(format_duration_ago(Duration::from_secs(10)), "just now");
        assert_eq!(format_duration_ago(Duration::from_secs(300)), "5m ago");
        assert_eq!(format_duration_ago(Duration::from_secs(7200)), "2h ago");
        assert_eq!(format_duration_ago(Duration::from_secs(86_400 * 4)), "4d ago");
        assert_eq!(format_duration_ago(Duration::from_secs(86_400 * 65)), "2mo ago");
        assert_eq!(format_duration_ago(Duration::from_secs(86_400 * 400)), "1y ago");
    }

    #[test]
    fn parses_package_name_with_folder_fallback() {
        let root = make_temp_dir("pkg_name");
        let named_dir = root.join("alpha-folder");
        let unnamed_dir = root.join("beta-folder");
        let invalid_dir = root.join("gamma-folder");
        fs::create_dir_all(&named_dir).unwrap();
        fs::create_dir_all(&unnamed_dir).unwrap();
        fs::create_dir_all(&invalid_dir).unwrap();

        let named_pkg = named_dir.join("package.json");
        fs::write(&named_pkg, r#"{"name": "@acme/web-app"}"#).unwrap();

        let unnamed_pkg = unnamed_dir.join("package.json");
        fs::write(&unnamed_pkg, r#"{"version": "1.0.0"}"#).unwrap();

        let invalid_pkg = invalid_dir.join("package.json");
        fs::write(&invalid_pkg, "{not valid json").unwrap();

        assert_eq!(parse_project_name(&named_pkg, &named_dir), "@acme/web-app");
        assert_eq!(parse_project_name(&unnamed_pkg, &unnamed_dir), "beta-folder");
        assert_eq!(parse_project_name(&invalid_pkg, &invalid_dir), "gamma-folder");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn skips_nested_node_modules_and_calculates_heavy_sizes() {
        let root = make_temp_dir("scan");

        let app_a = root.join("app-a");
        fs::create_dir_all(app_a.join("node_modules/nested-dep")).unwrap();
        fs::create_dir_all(app_a.join(".next")).unwrap();
        fs::create_dir_all(app_a.join(".git")).unwrap();

        fs::write(app_a.join("package.json"), r#"{"name": "app-a"}"#).unwrap();
        // Nested package.json inside node_modules MUST be ignored.
        fs::write(
            app_a.join("node_modules/nested-dep/package.json"),
            r#"{"name": "nested-dep"}"#,
        )
        .unwrap();
        // Nested package.json inside .next MUST be ignored.
        fs::write(
            app_a.join(".next/package.json"),
            r#"{"name": "next-standalone"}"#,
        )
        .unwrap();

        fs::write(app_a.join("node_modules/nested-dep/index.js"), vec![b'a'; 1000]).unwrap();
        fs::write(app_a.join(".next/bundle.js"), vec![b'b'; 500]).unwrap();

        let found = find_package_json_files(&root);
        assert_eq!(found.len(), 1);

        let inspected = inspect_project(&found[0]).expect("app-a should have heavy dirs");
        assert_eq!(inspected.name, "app-a");
        assert_eq!(inspected.heavy_dirs.len(), 2);
        // 1000 bytes in node_modules + size of nested package.json + 500 bytes in .next + .next/package.json
        let expected_min = 1500;
        assert!(inspected.total_bytes >= expected_min);

        fs::remove_dir_all(&root).unwrap();
    }
}
