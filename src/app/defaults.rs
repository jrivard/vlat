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

fn writable_config_path() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("VLAT_CONFIG") {
        return std::path::PathBuf::from(p);
    }
    crate::paths::xdg_config_dir().join("vlat").join("defaults")
}

struct DefaultsFileData {
    view: Option<String>,
    theme: Option<String>,
    sort: Option<String>,
    keys: Option<String>,
    window: Option<String>,
    scale: Option<f64>,
    span: Option<u64>,
    columns: Option<String>,
}

fn read_defaults_file(path: &std::path::Path) -> DefaultsFileData {
    let content = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(_) => {
            return DefaultsFileData {
                view: None,
                theme: None,
                sort: None,
                keys: None,
                window: None,
                scale: None,
                span: None,
                columns: None,
            }
        }
    };
    let mut d = DefaultsFileData {
        view: None,
        theme: None,
        sort: None,
        keys: None,
        window: None,
        scale: None,
        span: None,
        columns: None,
    };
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
                d.columns = Some(val);
            }
            _ => {}
        }
    }
    d
}

#[allow(clippy::too_many_arguments)]
#[expect(clippy::too_many_lines)]
pub(super) fn write_defaults_file(
    path: &std::path::Path,
    view: Option<&str>,
    theme: &str,
    sort: &str,
    keys: bool,
    window: u64,
    scale: Option<f64>,
    span: Option<u64>,
    cols: &str,
    save_view: Option<bool>,
    save_theme: Option<bool>,
    save_sort: Option<bool>,
    save_keys: Option<bool>,
    save_window: Option<bool>,
    save_scale: Option<bool>,
    save_span: Option<bool>,
    save_cols: Option<bool>,
) -> Result<(), String> {
    // Auto is the default for --max-range and --span: saving it means taking the key out.
    let save_scale = if save_scale == Some(true) && scale.is_none() {
        Some(false)
    } else {
        save_scale
    };
    let save_span = if save_span == Some(true) && span.is_none() {
        Some(false)
    } else {
        save_span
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
    // Some(true) = write current value, None = leave unchanged, Some(false) = delete key
    let existing = if path.exists() {
        std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read '{}': {}", path.display(), e))?
    } else {
        String::new()
    };

    let mut new_lines: Vec<String> = Vec::new();
    let mut view_written = false;
    let mut theme_written = false;
    let mut sort_written = false;
    let mut keys_written = false;
    let mut window_written = false;
    let mut scale_written = false;
    let mut span_written = false;
    let mut cols_written = false;

    for ln in existing.lines() {
        let trimmed = ln.trim();
        let key = trimmed
            .split(|c: char| c.is_whitespace() || c == '=')
            .next()
            .unwrap_or("");
        macro_rules! handle_key {
            ($action:expr, $written:expr, $new_val:expr) => {
                match $action {
                    Some(true) => {
                        if !$written {
                            new_lines.push($new_val);
                            $written = true;
                        }
                        // drop duplicates
                    }
                    None => {
                        new_lines.push(ln.to_string());
                    }
                    Some(false) => { /* clear: drop the line */ }
                }
            };
        }
        match key {
            "--view" => handle_key!(
                save_view,
                view_written,
                format!("--view={}", view.unwrap_or(""))
            ),
            "--theme" => handle_key!(save_theme, theme_written, format!("--theme={}", theme)),
            "--sort" => handle_key!(save_sort, sort_written, format!("--sort={}", sort)),
            "--keys" => handle_key!(save_keys, keys_written, format!("--keys={}", keys)),
            "--window" => handle_key!(
                save_window,
                window_written,
                format!("--window={}", crate::cli::format_window_hms(window))
            ),
            "--max-range" => {
                handle_key!(save_scale, scale_written, scale_line(scale.unwrap_or(0.0)))
            }
            "--span" => handle_key!(save_span, span_written, span_line(span.unwrap_or(0))),
            "--columns" => handle_key!(save_cols, cols_written, format!("--columns={}", cols)),
            _ => {
                new_lines.push(ln.to_string());
            }
        }
    }

    if save_view == Some(true) {
        if let Some(v) = view {
            if !view_written {
                new_lines.push(format!("--view={}", v));
            }
        }
    }
    if save_theme == Some(true) && !theme_written {
        new_lines.push(format!("--theme={}", theme));
    }
    if save_sort == Some(true) && !sort_written {
        new_lines.push(format!("--sort={}", sort));
    }
    if save_keys == Some(true) && !keys_written {
        new_lines.push(format!("--keys={}", keys));
    }
    if save_window == Some(true) && !window_written {
        new_lines.push(format!(
            "--window={}",
            crate::cli::format_window_hms(window)
        ));
    }
    if save_scale == Some(true) && !scale_written {
        if let Some(v) = scale {
            new_lines.push(scale_line(v));
        }
    }
    if save_span == Some(true) && !span_written {
        if let Some(v) = span {
            new_lines.push(span_line(v));
        }
    }
    if save_cols == Some(true) && !cols_written {
        new_lines.push(format!("--columns={}", cols));
    }

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create '{}': {}", parent.display(), e))?;
        }
    }

    let content = new_lines.join("\n") + "\n";
    std::fs::write(path, &content).map_err(|e| format!("cannot write '{}': {}", path.display(), e))
}

fn extra_stat_cli_name(stat: &crate::cli::ExtraStat) -> &'static str {
    use crate::cli::ExtraStat;
    match stat {
        ExtraStat::Mtr => "mtr",
        ExtraStat::Std => "std",
        ExtraStat::P01 => "p01",
        ExtraStat::P10 => "p10",
        ExtraStat::P50 => "p50",
        ExtraStat::P95 => "p95",
        ExtraStat::P99 => "p99",
        ExtraStat::Cv => "cv",
        ExtraStat::Srtt => "srtt",
        ExtraStat::Seen => "seen",
        ExtraStat::Lost => "lost",
        ExtraStat::Recent => "recent",
        ExtraStat::Bar => "bar",
        ExtraStat::Status => "status",
        ExtraStat::Quality => "quality",
        ExtraStat::Jitpct => "jitpct",
        ExtraStat::Loss => "loss",
        ExtraStat::Events => "events",
        _ => "?",
    }
}

pub(super) fn make_save_defaults_dialog(
    view_cli: Option<&'static str>,
    theme_name: &'static str,
    sort_cli: &'static str,
    show_col_keys: bool,
    window_secs: u64,
    max_range: Option<f64>,
    span_secs: Option<u64>,
    extra_stats: &[crate::cli::ExtraStat],
) -> crate::ui::dialogs::DialogMode {
    let config_path = writable_config_path();
    let f = read_defaults_file(&config_path);
    let has_view = view_cli.is_some();

    // Build CLI string for current extra_stats
    let cols_cli = if extra_stats.is_empty() {
        "none".to_string()
    } else {
        extra_stats
            .iter()
            .map(extra_stat_cli_name)
            .collect::<Vec<_>>()
            .join(",")
    };

    // Delta from the default set
    let default_cols = crate::cli::default_extra_stats();
    let mut delta_parts: Vec<String> = Vec::new();
    for stat in &default_cols {
        if !extra_stats.contains(stat) {
            delta_parts.push(format!("-{}", extra_stat_cli_name(stat)));
        }
    }
    for stat in extra_stats {
        if !default_cols.contains(stat) {
            delta_parts.push(format!("+{}", extra_stat_cli_name(stat)));
        }
    }
    let cols_delta = if delta_parts.is_empty() {
        "default".to_string()
    } else {
        delta_parts.join(" ")
    };

    crate::ui::dialogs::DialogMode::SaveDefaults {
        view_name: view_cli,
        theme_name,
        sort_name: sort_cli,
        config_path: config_path.display().to_string(),
        save_view: None,
        save_theme: None,
        save_sort: None,
        save_keys: None,
        save_window: None,
        save_scale: None,
        save_span: None,
        save_cols: None,
        cursor: if has_view { 0 } else { 1 },
        keys_current: show_col_keys,
        window_current: window_secs,
        scale_current: max_range,
        span_current: span_secs,
        cols_delta,
        cols_cli,
        file_view: f.view,
        file_theme: f.theme,
        file_sort: f.sort,
        file_keys: f.keys,
        file_window: f.window,
        file_scale: f.scale,
        file_span: f.span,
        file_cols: f.columns,
    }
}

#[cfg(test)]
mod defaults_file_scale_tests {
    use super::*;

    fn write(
        dir: &std::path::Path,
        existing: &str,
        scale: Option<f64>,
        save_scale: Option<bool>,
    ) -> String {
        let path = dir.join("defaults");
        std::fs::write(&path, existing).unwrap();
        write_defaults_file(
            &path,
            Some("graph"),
            "nord",
            "none",
            true,
            3600,
            scale,
            None,
            "none",
            None,
            None,
            None,
            None,
            None,
            save_scale,
            None,
            None,
        )
        .unwrap();
        std::fs::read_to_string(&path).unwrap()
    }

    #[test]
    fn span_row_saves_replaces_and_clears_span() {
        let dir = std::env::temp_dir().join(format!("vlat-defaults-span-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("defaults");
        let write = |existing: &str, span: Option<u64>, save_span: Option<bool>| {
            std::fs::write(&path, existing).unwrap();
            write_defaults_file(
                &path,
                Some("graph"),
                "nord",
                "none",
                true,
                3600,
                None,
                span,
                "none",
                None,
                None,
                None,
                None,
                None,
                None,
                save_span,
                None,
            )
            .unwrap();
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
