// vlat - A colorful, pretty and over-engineered yet easy to use ping monitoring utility.
// Copyright (C) 2026  Jason D. Rivard <code@jrivard.org>
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! The defaults file: reading it, writing it, and the "save defaults" dialog
//! built from its current contents.

use crate::cli::{ExtraStat, SortMode, ViewMode};
use crate::ui::dialogs::{
    DefaultsFileValues, DefaultsValues, DialogMode, SaveChoices, SaveDefaultsDialog,
};

fn writable_config_path() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("VLAT_CONFIG") {
        return std::path::PathBuf::from(p);
    }
    crate::paths::xdg_config_dir().join("vlat").join("defaults")
}

fn read_defaults_file(path: &std::path::Path) -> DefaultsFileValues {
    let content = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(_) => return DefaultsFileValues::default(),
    };
    let mut d = DefaultsFileValues::default();
    for line in content.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.splitn(2, |c: char| c.is_whitespace() || c == '=');
        let key = parts.next().unwrap_or("");
        let val = parts.next().unwrap_or("").to_string();
        match key {
            "--view" => {
                d.view = Some(val);
            }
            "--theme" => {
                d.theme = Some(val);
            }
            "--sort" => {
                d.sort = Some(val);
            }
            "--keys" => {
                d.keys = Some(val);
            }
            "--window" => {
                d.window = Some(val);
            }
            "--max-range" => {
                d.scale = crate::ui::dialogs::parse_scale_input(&val);
            }
            "--span" => {
                d.span = crate::cli::parse_duration_ms(val.trim())
                    .ok()
                    .map(|ms| ms / 1000);
            }
            "--columns" => {
                d.cols = Some(val);
            }
            "--history-rows" => {
                d.history_rows = Some(val);
            }
            _ => {}
        }
    }
    d
}

/// Why the defaults file couldn't be updated.
#[derive(Debug, thiserror::Error)]
pub(super) enum DefaultsFileError {
    #[error("cannot read '{}': {error}", .path.display())]
    Read {
        path: std::path::PathBuf,
        error: std::io::Error,
    },
    #[error("cannot create '{}': {error}", .path.display())]
    CreateDir {
        path: std::path::PathBuf,
        error: std::io::Error,
    },
    #[error("cannot write '{}': {error}", .path.display())]
    Write {
        path: std::path::PathBuf,
        error: std::io::Error,
    },
}

pub(super) fn write_defaults_file(
    path: &std::path::Path,
    current: &DefaultsValues,
    save: SaveChoices,
) -> Result<(), DefaultsFileError> {
    let DefaultsValues {
        view,
        theme,
        sort,
        keys,
        window,
        scale,
        span,
        ref cols,
        history_rows,
    } = *current;
    // Auto is the default for --max-range and --span: saving it means taking the key out.
    let save_scale = if save.scale == Some(true) && scale.is_none() {
        Some(false)
    } else {
        save.scale
    };
    let save_span = if save.span == Some(true) && span.is_none() {
        Some(false)
    } else {
        save.span
    };
    let span_line = |v: u64| format!("--span={}", crate::cli::format_window_hms(v));
    let scale_line = |v: f64| {
        format!(
            "--max-range={}",
            if v.fract() == 0.0 {
                format!("{:.0}", v)
            } else {
                v.to_string()
            }
        )
    };
    let key = |key, action, line, has_value| DefaultsKey {
        key,
        action,
        line,
        has_value,
    };
    let keys = [
        key(
            "--view",
            save.view,
            format!("--view={}", view.map_or("", ViewMode::cli_name)),
            view.is_some(),
        ),
        key("--theme", save.theme, format!("--theme={}", theme), true),
        key("--sort", save.sort, format!("--sort={}", sort), true),
        key("--keys", save.keys, format!("--keys={}", keys), true),
        key(
            "--window",
            save.window,
            format!("--window={}", crate::cli::format_window_hms(window)),
            true,
        ),
        key(
            "--max-range",
            save_scale,
            scale_line(scale.unwrap_or(0.0)),
            scale.is_some(),
        ),
        key(
            "--span",
            save_span,
            span_line(span.unwrap_or(0)),
            span.is_some(),
        ),
        key("--columns", save.cols, format!("--columns={}", cols), true),
        key(
            "--history-rows",
            save.history_rows,
            format!("--history-rows={}", history_rows),
            true,
        ),
    ];

    let existing = if path.exists() {
        std::fs::read_to_string(path).map_err(|error| DefaultsFileError::Read {
            path: path.to_path_buf(),
            error,
        })?
    } else {
        String::new()
    };
    let new_lines = merge_defaults(&existing, &keys);

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|error| DefaultsFileError::CreateDir {
                path: parent.to_path_buf(),
                error,
            })?;
        }
    }

    let content = new_lines.join("\n") + "\n";
    std::fs::write(path, &content).map_err(|error| DefaultsFileError::Write {
        path: path.to_path_buf(),
        error,
    })
}

/// One flag the defaults file can save.
struct DefaultsKey {
    key: &'static str,
    /// Some(true) = write the current value, None = leave unchanged,
    /// Some(false) = delete the key.
    action: Option<bool>,
    /// The line holding the current value.
    line: String,
    /// Whether there's a current value to add when the file lacks the key.
    has_value: bool,
}

/// The defaults file's lines with `keys` applied to `existing`: saved keys
/// replace the first line that sets them (dropping duplicates) or, when
/// missing, go at the end in `keys` order; cleared keys are dropped; every
/// other line is kept as it was.
fn merge_defaults(existing: &str, keys: &[DefaultsKey]) -> Vec<String> {
    let mut new_lines: Vec<String> = Vec::new();
    let mut written = vec![false; keys.len()];
    for ln in existing.lines() {
        let key = ln
            .trim()
            .split(|c: char| c.is_whitespace() || c == '=')
            .next()
            .unwrap_or("");
        let Some(i) = keys.iter().position(|k| k.key == key) else {
            new_lines.push(ln.to_string());
            continue;
        };
        match keys[i].action {
            Some(true) => {
                if !written[i] {
                    new_lines.push(keys[i].line.clone());
                    written[i] = true;
                }
                // drop duplicates
            }
            None => new_lines.push(ln.to_string()),
            Some(false) => { /* clear: drop the line */ }
        }
    }
    for (k, done) in keys.iter().zip(written) {
        if k.action == Some(true) && k.has_value && !done {
            new_lines.push(k.line.clone());
        }
    }
    new_lines
}

/// `--columns` for the current extra columns. Given as additions to `default`
/// where possible: naming p95 would turn it on in the single view.
fn columns_value(args: &crate::cli::Args) -> String {
    let mut stats = args.extra_stats.clone();
    let default = crate::cli::default_extra_stats();
    let mut names = Vec::new();
    if default.iter().all(|s| stats.contains(s)) {
        stats.retain(|s| !default.contains(s));
        names.push("default");
    }
    let single = [
        (ExtraStat::Status, args.single_status),
        (ExtraStat::P95, args.single_p95),
    ];
    for (stat, on) in single {
        if on && !stats.contains(&stat) {
            stats.push(stat);
        }
    }
    names.extend(stats.iter().map(ExtraStat::cli_name));
    if names.is_empty() {
        return "none".to_string();
    }
    names.join(",")
}

pub(super) fn make_save_defaults_dialog(
    view: Option<ViewMode>,
    sort: SortMode,
    show_col_keys: bool,
    args: &crate::cli::Args,
) -> DialogMode {
    let extra_stats = &args.extra_stats;
    let config_path = writable_config_path();
    let has_view = view.is_some();

    let cols_cli = columns_value(args);

    // Delta from the default set
    let default_cols = crate::cli::default_extra_stats();
    let mut delta_parts: Vec<String> = Vec::new();
    for stat in &default_cols {
        if !extra_stats.contains(stat) {
            delta_parts.push(format!("-{}", stat.cli_name()));
        }
    }
    for stat in extra_stats {
        if !default_cols.contains(stat) {
            delta_parts.push(format!("+{}", stat.cli_name()));
        }
    }
    let cols_delta = if delta_parts.is_empty() {
        "default".to_string()
    } else {
        delta_parts.join(" ")
    };

    DialogMode::SaveDefaults(SaveDefaultsDialog {
        config_path: config_path.display().to_string(),
        cursor: if has_view { 0 } else { 1 },
        current: DefaultsValues {
            view,
            theme: args.theme.name,
            sort,
            keys: show_col_keys,
            window: args.window,
            scale: args.max_range,
            span: args.span,
            cols: cols_cli,
            history_rows: args.history_rows,
        },
        cols_delta,
        save: SaveChoices::default(),
        file: read_defaults_file(&config_path),
    })
}

#[cfg(test)]
mod defaults_file_scale_tests {
    use super::*;

    /// Current values with neither a max range nor a span.
    fn test_values() -> DefaultsValues {
        DefaultsValues {
            view: Some(ViewMode::Graph),
            theme: "nord",
            sort: SortMode::None,
            keys: true,
            window: 3600,
            scale: None,
            span: None,
            cols: "none".to_string(),
            history_rows: 0,
        }
    }

    fn write(
        dir: &std::path::Path,
        existing: &str,
        scale: Option<f64>,
        save_scale: Option<bool>,
    ) -> String {
        let path = dir.join("defaults");
        std::fs::write(&path, existing).unwrap();
        let current = DefaultsValues {
            scale,
            ..test_values()
        };
        let save = SaveChoices {
            scale: save_scale,
            ..SaveChoices::default()
        };
        write_defaults_file(&path, &current, save).unwrap();
        std::fs::read_to_string(&path).unwrap()
    }

    #[test]
    fn history_rows_row_saves_replaces_and_clears() {
        let dir =
            std::env::temp_dir().join(format!("vlat-defaults-history-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("defaults");
        let write = |existing: &str, rows: u16, save_rows: Option<bool>| {
            std::fs::write(&path, existing).unwrap();
            let current = DefaultsValues {
                history_rows: rows,
                ..test_values()
            };
            let save = SaveChoices {
                history_rows: save_rows,
                ..SaveChoices::default()
            };
            write_defaults_file(&path, &current, save).unwrap();
            std::fs::read_to_string(&path).unwrap()
        };
        assert_eq!(
            write("--theme=nord\n", 6, Some(true)),
            "--theme=nord\n--history-rows=6\n"
        );
        assert_eq!(read_defaults_file(&path).history_rows.as_deref(), Some("6"));
        assert_eq!(
            write("--history-rows 3\n--sort=avg\n", 8, Some(true)),
            "--history-rows=8\n--sort=avg\n"
        );
        assert_eq!(
            write("--history-rows=3\n--sort=avg\n", 8, None),
            "--history-rows=3\n--sort=avg\n",
            "skip leaves it"
        );
        assert_eq!(
            write("--history-rows=3\n--sort=avg\n", 8, Some(false)),
            "--sort=avg\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn span_row_saves_replaces_and_clears_span() {
        let dir = std::env::temp_dir().join(format!("vlat-defaults-span-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("defaults");
        let write = |existing: &str, span: Option<u64>, save_span: Option<bool>| {
            std::fs::write(&path, existing).unwrap();
            let current = DefaultsValues {
                span,
                ..test_values()
            };
            let save = SaveChoices {
                span: save_span,
                ..SaveChoices::default()
            };
            write_defaults_file(&path, &current, save).unwrap();
            std::fs::read_to_string(&path).unwrap()
        };
        assert_eq!(
            write("--theme=nord\n", Some(900), Some(true)),
            "--theme=nord\n--span=15m\n"
        );
        assert_eq!(
            write("--span 10m\n--sort=avg\n", Some(5400), Some(true)),
            "--span=1h30m\n--sort=avg\n"
        );
        assert_eq!(read_defaults_file(&path).span, Some(5400));
        // Saving auto, or clearing, takes the key out; skip leaves it.
        assert_eq!(
            write("--span=10m\n--sort=avg\n", None, Some(true)),
            "--sort=avg\n"
        );
        assert_eq!(
            write("--span=10m\n--sort=avg\n", Some(900), Some(false)),
            "--sort=avg\n"
        );
        assert_eq!(write("--span=10m\n", Some(900), None), "--span=10m\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scale_row_saves_replaces_and_clears_max_range() {
        let dir = std::env::temp_dir().join(format!("vlat-defaults-scale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Save adds it; other keys untouched.
        assert_eq!(
            write(&dir, "--theme=nord\n", Some(200.0), Some(true)),
            "--theme=nord\n--max-range=200\n"
        );
        // Save replaces an existing value in place; fractional values keep their decimals.
        assert_eq!(
            write(&dir, "--max-range 50\n--sort=avg\n", Some(12.5), Some(true)),
            "--max-range=12.5\n--sort=avg\n"
        );
        // Saving auto has no value to write, so it takes the key out.
        assert_eq!(
            write(&dir, "--max-range=50\n--sort=avg\n", None, Some(true)),
            "--sort=avg\n"
        );
        // Skip leaves it; clear removes it.
        assert_eq!(
            write(&dir, "--max-range=50\n", Some(200.0), None),
            "--max-range=50\n"
        );
        assert_eq!(
            write(
                &dir,
                "--max-range=50\n--sort=avg\n",
                Some(200.0),
                Some(false)
            ),
            "--sort=avg\n"
        );
        // Read back for the dialog's "saved default" column.
        let path = dir.join("defaults");
        std::fs::write(&path, "--max-range=300\n").unwrap();
        assert_eq!(read_defaults_file(&path).scale, Some(300.0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod columns_value_tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn saved_columns_come_back_the_same_in_every_view() {
        let parse = |columns: &str| {
            let mut args = crate::cli::Args::parse_from(["vlat", "h", "--columns", columns]);
            args.settle_columns().unwrap();
            args
        };
        for (given, saved) in [
            ("default", "default"),
            ("default,mtr", "default,mtr"),
            ("default,p95", "default,p95"),
            ("default,status", "default,status"),
            ("none", "none"),
            ("recent,mtr", "mtr,recent"),
        ] {
            let args = parse(given);
            assert_eq!(columns_value(&args), saved);
            let back = parse(saved);
            assert_eq!(back.extra_stats, args.extra_stats, "{given}");
            assert_eq!(
                back.single_extra_stats(),
                args.single_extra_stats(),
                "{given}"
            );
        }
        // Turned on in the single view's column dialog.
        let mut args = parse("default");
        args.single_p95 = true;
        assert_eq!(columns_value(&args), "default,p95");
    }
}
