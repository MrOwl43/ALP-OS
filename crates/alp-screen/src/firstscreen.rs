// crates/alp-screen/src/firstscreen.rs
//
// Pure model for the first setup screen.  The model loads languages and
// resolutions from JSON files and exposes simple validation logic.
// The scale options are integer percentages (e.g. 50, 75, 100, 125).
//
// The module contains no UI code and can be unit‑tested without GTK or
// GObject dependencies.

#![allow(clippy::needless_lifetimes)] // used in tests for clarity

use std::error::Error;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

/// The result of a hardware check performed during the first setup.
pub trait HardwareCheck {
    /// Returns `true` when the check succeeded.
    fn is_ok(&self) -> bool;
}

/// A language entry used by the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Language {
    /// Two‑letter ISO code (e.g. `"en"`).
    pub code: String,
    /// User‑friendly name (e.g. `"English"`).
    pub display: String,
}

/// A display resolution used by the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// The complete model for the first screen.
#[derive(Clone)]
pub struct FirstScreenModel {
    /// The hardware check performed during the first setup.
    pub hardware_check: Arc<dyn HardwareCheck>,
    /// Available languages.
    pub languages: Vec<Language>,
    /// Available resolutions.
    pub resolutions: Vec<Resolution>,
    /// Scale options expressed as integer percentages.
    pub scale_options: Vec<u32>,
    /// Index of the currently selected language.
    pub selected_language: usize,
    /// Index of the currently selected resolution.
    pub selected_resolution: usize,
    /// Currently selected scale percentage.
    pub selected_scale_percent: u32,
}

impl FirstScreenModel {
    /// Create a new model.
    ///
    /// * `hardware_check` – an object implementing `HardwareCheck`.
    /// * `lang_path` – path to the JSON file containing languages.
    /// * `res_path` – path to the JSON file containing resolutions.
    ///
    /// The function will read the two files and fall back to default
    /// values if the files are missing or empty.
    pub fn new(
        hardware_check: Arc<dyn HardwareCheck>,
        lang_path: &Path,
        res_path: &Path,
    ) -> Result<Self, Box<dyn Error>> {
        let languages = load_languages(lang_path)?;
        let resolutions = load_resolutions(res_path)?;
        let scale_options = vec![50, 75, 100, 125];
        Ok(Self {
            hardware_check,
            languages,
            resolutions,
            scale_options,
            selected_language: 0,
            selected_resolution: 0,
            selected_scale_percent: 100,
        })
    }

    /// Validate that the current selections are within bounds.
    ///
    /// Returns `Ok(())` if everything is fine, otherwise an error string
    /// describing the first problem encountered.
    pub fn validate(&self) -> Result<(), String> {
        if self.selected_language >= self.languages.len() {
            return Err(format!(
                "Selected language index {} out of bounds",
                self.selected_language
            ));
        }
        if self.selected_resolution >= self.resolutions.len() {
            return Err(format!(
                "Selected resolution index {} out of bounds",
                self.selected_resolution
            ));
        }
        if !self.scale_options.contains(&self.selected_scale_percent) {
            return Err(format!(
                "Scale percent {} not in options",
                self.selected_scale_percent
            ));
        }
        Ok(())
    }
}

// -----------------------------------------------------------------------------
// Helper functions for loading JSON data
// -----------------------------------------------------------------------------
use serde_json::Value;

/// Load a list of languages from a JSON file.
///
/// The file must contain a JSON array of objects with `code` and `display`
fn load_languages(path: &Path) -> Result<Vec<Language>, Box<dyn Error>> {
    match File::open(path) {
        Ok(mut file) => {
            let mut contents = String::new();
            file.read_to_string(&mut contents)?;
            let v: Value = serde_json::from_str(&contents)?;
            if let Some(arr) = v.as_array() {
                let mut langs = Vec::new();
                for item in arr {
                    let code = item.get("code").and_then(Value::as_str);
                    let display = item.get("display").and_then(Value::as_str);
                    if let (Some(code), Some(display)) = (code, display) {
                        langs.push(Language {
                            code: code.to_string(),
                            display: display.to_string(),
                        });
                    }
                }
                if langs.is_empty() {
                    Ok(default_languages())
                } else {
                    Ok(langs)
                }
            } else {
                Ok(default_languages())
            }
        }
        Err(_) => Ok(default_languages()),
    }
}

/// Load a list of resolutions from a JSON file.
///
/// The file must contain a JSON array of objects with `width` and `height`
fn load_resolutions(path: &Path) -> Result<Vec<Resolution>, Box<dyn Error>> {
    match File::open(path) {
        Ok(mut file) => {
            let mut contents = String::new();
            file.read_to_string(&mut contents)?;
            let v: Value = serde_json::from_str(&contents)?;
            if let Some(arr) = v.as_array() {
                let mut resos = Vec::new();
                for item in arr {
                    let width = item.get("width").and_then(Value::as_u64);
                    let height = item.get("height").and_then(Value::as_u64);
                    if let (Some(w), Some(h)) = (width, height) {
                        resos.push(Resolution {
                            width: w as u32,
                            height: h as u32,
                        });
                    }
                }
                if resos.is_empty() {
                    Ok(default_resolutions())
                } else {
                    Ok(resos)
                }
            } else {
                Ok(default_resolutions())
            }
        }
        Err(_) => Ok(default_resolutions()),
    }
}

fn default_languages() -> Vec<Language> {
    vec![Language {
        code: "en".to_string(),
        display: "English".to_string(),
    }]
}

fn default_resolutions() -> Vec<Resolution> {
    vec![Resolution {
        width: 800,
        height: 600,
    }]
}

// -----------------------------------------------------------------------------
// Tests
// -----------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{File, remove_file};
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::Arc;

    #[derive(Clone)]
    struct DummyCheck {
        ok: bool,
    }

    impl HardwareCheck for DummyCheck {
        fn is_ok(&self) -> bool {
            self.ok
        }
    }

    fn temp_path(file: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(file);
        p
    }

    fn write_json(path: &Path, content: &str) {
        let mut f = File::create(path).unwrap();
        f.write_all(content.as_bytes()).unwrap();
    }

    #[test]
    fn load_valid_languages() {
        let path = temp_path("langs.json");
        let content = r#"
            [
                {"code":"en","display":"English"},
                {"code":"fr","display":"Français"}
            ]
        "#;
        write_json(&path, content);

        let langs = load_languages(&path).unwrap();
        assert_eq!(langs.len(), 2);
        assert_eq!(langs[0].code, "en");
        assert_eq!(langs[0].display, "English");
        assert_eq!(langs[1].code, "fr");
        assert_eq!(langs[1].display, "Français");

        remove_file(path).unwrap();
    }

    #[test]
    fn load_missing_languages_fallback() {
        let path = temp_path("nonexistent.json");
        let langs = load_languages(&path).unwrap();
        assert_eq!(langs.len(), 1);
        assert_eq!(langs[0].code, "en");
    }

    #[test]
    fn load_valid_resolutions() {
        let path = temp_path("res.json");
        let content = r#"
            [
                {"width":800,"height":600},
                {"width":1024,"height":768}
            ]
        "#;
        write_json(&path, content);

        let res = load_resolutions(&path).unwrap();
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].width, 800);
        assert_eq!(res[0].height, 600);
        assert_eq!(res[1].width, 1024);
        assert_eq!(res[1].height, 768);

        remove_file(path).unwrap();
    }

    #[test]
    fn load_missing_resolutions_fallback() {
        let path = temp_path("nonexistent_res.json");
        let res = load_resolutions(&path).unwrap();
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].width, 800);
    }

    #[test]
    fn model_initialization_and_validation() {
        let lang_path = temp_path("langs_init.json");
        let res_path = temp_path("res_init.json");
        write_json(&lang_path, r#"[{"code":"de","display":"Deutsch"}]"#);
        write_json(&res_path, r#"[{"width":1280,"height":720}]"#);

        let model = FirstScreenModel::new(Arc::new(DummyCheck { ok: true }), &lang_path, &res_path)
            .unwrap();

        assert_eq!(model.languages.len(), 1);
        assert_eq!(model.resolutions.len(), 1);
        assert_eq!(model.scale_options, vec![50, 75, 100, 125]);
        assert_eq!(model.selected_language, 0);
        assert_eq!(model.selected_resolution, 0);
        assert_eq!(model.selected_scale_percent, 100);

        assert!(model.validate().is_ok());

        remove_file(lang_path).unwrap();
        remove_file(res_path).unwrap();
    }

    #[test]
    fn validation_fails_on_oob_indices() {
        let base = FirstScreenModel {
            hardware_check: Arc::new(DummyCheck { ok: true }),
            languages: default_languages(),
            resolutions: default_resolutions(),
            scale_options: vec![50, 75, 100, 125],
            selected_language: 0,
            selected_resolution: 0,
            selected_scale_percent: 100,
        };

        // OOB language
        let mut m = base.clone();
        m.selected_language = 99;
        assert!(m.validate().is_err());

        // OOB resolution
        let mut m = base.clone();
        m.selected_language = 0;
        m.selected_resolution = 99;
        assert!(m.validate().is_err());

        // OOB scale
        let mut m = base.clone();
        m.selected_resolution = 0;
        m.selected_scale_percent = 42;
        assert!(m.validate().is_err());
    }
}
