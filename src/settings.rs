//! Persistent settings, stored as a flat INI file next to the executable.

use anyhow::{Context, Result, anyhow};
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Settings {
    pub show_free: bool,
    pub show_unknown: bool,
    pub show_total: bool,
    pub show_file_types: bool,
    pub show_treemap: bool,
    pub show_toolbar: bool,
    pub show_statusbar: bool,
    pub selected_drive: Option<String>,
    pub selected_folder: Option<String>,
    pub sort_col: String,
    pub sort_asc: bool,
    pub window_w: i32,
    pub window_h: i32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            show_free: false,
            show_unknown: false,
            show_total: false,
            show_file_types: true,
            show_treemap: true,
            show_toolbar: true,
            show_statusbar: true,
            selected_drive: Some("C:\\".to_string()),
            selected_folder: default_folder(),
            sort_col: "size".to_string(),
            sort_asc: false,
            window_w: 1200,
            window_h: 800,
        }
    }
}

impl Settings {
    /// `<exe name>.ini` beside the executable, so the app stays portable.
    pub fn file_path() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        Some(exe.with_extension("ini"))
    }

    pub fn load() -> Settings {
        let Some(path) = Self::file_path() else {
            return Settings::default();
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => Settings::parse(&text),
            Err(_) => {
                // First run (or the file was deleted): write the defaults out so
                // the INI exists next to the executable from then on.
                let settings = Settings::default();
                if let Err(err) = settings.save() {
                    eprintln!(
                        "warning: could not create {}: {err:#}",
                        path.display()
                    );
                }
                settings
            }
        }
    }

    /// Parse the flat `key=value` INI format, ignoring comments and unknown keys.
    fn parse(text: &str) -> Settings {
        // Tolerate a UTF-8 BOM, which some editors and PowerShell add.
        let text = text.trim_start_matches('\u{feff}');
        let mut settings = Settings::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty()
                || line.starts_with('#')
                || line.starts_with(';')
            {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            settings.apply(key.trim(), value.trim());
        }
        settings
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::file_path().ok_or_else(|| {
            anyhow!("cannot locate the executable")
        })?;
        std::fs::write(&path, self.to_ini()).with_context(|| {
            format!("could not write {}", path.display())
        })
    }

    fn apply(
        &mut self,
        key: &str,
        value: &str,
    ) {
        match key {
            "show_free" => {
                self.show_free =
                    parse_bool(value).unwrap_or(self.show_free)
            }
            "show_unknown" => {
                self.show_unknown =
                    parse_bool(value).unwrap_or(self.show_unknown)
            }
            "show_total" => {
                self.show_total =
                    parse_bool(value).unwrap_or(self.show_total)
            }
            "show_file_types" => {
                self.show_file_types =
                    parse_bool(value).unwrap_or(self.show_file_types)
            }
            "show_treemap" => {
                self.show_treemap =
                    parse_bool(value).unwrap_or(self.show_treemap)
            }
            "show_toolbar" => {
                self.show_toolbar =
                    parse_bool(value).unwrap_or(self.show_toolbar)
            }
            "show_statusbar" => {
                self.show_statusbar =
                    parse_bool(value).unwrap_or(self.show_statusbar)
            }
            "selected_drive" => {
                self.selected_drive = parse_optional(value)
            }
            "selected_folder" => {
                self.selected_folder = parse_optional(value)
            }
            "sort_col" => {
                if !value.is_empty() {
                    self.sort_col = value.to_string();
                }
            }
            "sort_asc" => {
                self.sort_asc =
                    parse_bool(value).unwrap_or(self.sort_asc)
            }
            "window_w" => {
                if let Ok(number) = value.parse::<i32>() {
                    self.window_w = number;
                }
            }
            "window_h" => {
                if let Ok(number) = value.parse::<i32>() {
                    self.window_h = number;
                }
            }
            _ => {}
        }
    }

    fn to_ini(&self) -> String {
        let mut out = String::new();
        push_bool(&mut out, "show_free", self.show_free);
        push_bool(&mut out, "show_unknown", self.show_unknown);
        push_bool(&mut out, "show_total", self.show_total);
        push_bool(&mut out, "show_file_types", self.show_file_types);
        push_bool(&mut out, "show_treemap", self.show_treemap);
        push_bool(&mut out, "show_toolbar", self.show_toolbar);
        push_bool(&mut out, "show_statusbar", self.show_statusbar);
        push_optional(
            &mut out,
            "selected_drive",
            &self.selected_drive,
        );
        push_optional(
            &mut out,
            "selected_folder",
            &self.selected_folder,
        );
        out.push_str("sort_col=");
        out.push_str(&self.sort_col);
        out.push('\n');
        push_bool(&mut out, "sort_asc", self.sort_asc);
        out.push_str(&format!("window_w={}\n", self.window_w));
        out.push_str(&format!("window_h={}\n", self.window_h));
        out
    }

    /// Start folder: prefer the last scanned folder, then the selected drive.
    pub fn start_path(&self) -> PathBuf {
        if let Some(folder) = &self.selected_folder {
            let path = PathBuf::from(folder);
            if path.is_dir() {
                return path;
            }
        }
        if let Some(drive) = &self.selected_drive {
            let path = PathBuf::from(drive);
            if path.is_dir() {
                return path;
            }
        }
        PathBuf::from("C:\\")
    }
}

fn default_folder() -> Option<String> {
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let desktop = PathBuf::from(profile).join("Desktop");
        if desktop.is_dir() {
            return Some(desktop.display().to_string());
        }
    }
    None
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_optional(value: &str) -> Option<String> {
    if value.is_empty()
        || value.eq_ignore_ascii_case("null")
        || value.eq_ignore_ascii_case("none")
    {
        None
    } else {
        Some(value.to_string())
    }
}

fn push_bool(
    out: &mut String,
    key: &str,
    value: bool,
) {
    out.push_str(key);
    out.push('=');
    out.push_str(if value { "true" } else { "false" });
    out.push('\n');
}

fn push_optional(
    out: &mut String,
    key: &str,
    value: &Option<String>,
) {
    out.push_str(key);
    out.push('=');
    if let Some(value) = value {
        out.push_str(value);
    }
    out.push('\n');
}
