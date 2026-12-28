//! Localized UTF-8 message loader compatible with Shimeji-ee language files.
//!
//! Reads the active `Language` setting from `conf/settings.properties`, merges
//! legacy `conf/language*.properties` bundles, and then overlays modern UTF-8
//! TOML locale files from `conf/locales/<lang>.toml` when present.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::properties;

const SETTINGS_REL_PATH: &str = "conf/settings.properties";
const DEFAULT_LANG_REL_PATH: &str = "conf/language.properties";
const DEFAULT_TOML_REL_PATH: &str = "conf/locales/en.toml";

/// Loaded localization bundle with English fallback strings.
#[derive(Debug, Clone, Default)]
pub struct AiMessages {
    entries: HashMap<String, String>,
    active_language: Option<String>,
}

impl AiMessages {
    /// Loads language files relative to the given base directory (e.g. `.`).
    pub fn load_from_base_dir(base_dir: &Path) -> Self {
        let settings_path = base_dir.join(SETTINGS_REL_PATH);
        let active_language = read_configured_language(&settings_path);
        Self::load_with_language(base_dir, active_language)
    }

    /// Loads language files explicitly for `lang` (e.g. `"pt-BR"` or `"en"`).
    pub fn load_for_language(base_dir: &Path, lang: &str) -> Self {
        let cleaned = lang.trim();
        let active_language = if cleaned.is_empty() {
            None
        } else {
            Some(cleaned.to_string())
        };
        Self::load_with_language(base_dir, active_language)
    }

    /// Lists available language identifiers discovered under `conf/` and `conf/locales/`.
    pub fn available_languages(base_dir: &Path) -> Vec<String> {
        let mut langs = std::collections::BTreeSet::new();
        langs.insert("en".to_string());
        langs.insert("pt-BR".to_string());
        if let Ok(entries) = fs::read_dir(base_dir.join("conf")) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if let Some(code) = name
                        .strip_prefix("language_")
                        .and_then(|s| s.strip_suffix(".properties"))
                    {
                        if !code.is_empty() {
                            langs.insert(code.replace('_', "-"));
                        }
                    }
                }
            }
        }
        if let Ok(entries) = fs::read_dir(base_dir.join("conf/locales")) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if let Some(code) = name.strip_suffix(".toml") {
                        if !code.is_empty() {
                            langs.insert(code.to_string());
                        }
                    }
                }
            }
        }
        langs.into_iter().collect()
    }

    fn load_with_language(base_dir: &Path, active_language: Option<String>) -> Self {
        let mut merged = HashMap::new();
        let default_path = base_dir.join(DEFAULT_LANG_REL_PATH);
        if default_path.is_file() {
            if let Ok(map) = properties::load_file(&default_path) {
                merged.extend(map);
            }
        }

        if let Some(ref lang) = active_language {
            let normalized = lang.replace('-', "_");
            let full_path = base_dir.join(format!("conf/language_{normalized}.properties"));
            if full_path.is_file() {
                if let Ok(map) = properties::load_file(&full_path) {
                    merged.extend(map);
                }
            } else if let Some((short, _)) = normalized.split_once('_') {
                let short_path = base_dir.join(format!("conf/language_{short}.properties"));
                if short_path.is_file() {
                    if let Ok(map) = properties::load_file(&short_path) {
                        merged.extend(map);
                    }
                }
            }
        }

        // Overlay modern UTF-8 TOML locale overrides (preserves leading/trailing whitespace cleanly).
        let default_toml = base_dir.join(DEFAULT_TOML_REL_PATH);
        if default_toml.is_file() {
            overlay_toml_file(&default_toml, &mut merged);
        }

        if let Some(ref lang) = active_language {
            let normalized = lang.replace('-', "_");
            let exact_hyphen = base_dir.join(format!("conf/locales/{lang}.toml"));
            let exact_under = base_dir.join(format!("conf/locales/{normalized}.toml"));
            if exact_hyphen.is_file() {
                overlay_toml_file(&exact_hyphen, &mut merged);
            } else if exact_under.is_file() {
                overlay_toml_file(&exact_under, &mut merged);
            } else if let Some((short, _)) = normalized.split_once('_') {
                let short_toml = base_dir.join(format!("conf/locales/{short}.toml"));
                if short_toml.is_file() {
                    overlay_toml_file(&short_toml, &mut merged);
                }
            }
        }

        Self {
            entries: merged,
            active_language,
        }
    }

    /// Creates an [`AiMessages`] instance from an in-memory map (ideal for unit tests).
    pub fn from_map(entries: HashMap<String, String>) -> Self {
        Self {
            entries,
            active_language: None,
        }
    }

    /// Returns the configured `Language` value from `settings.properties`, if present.
    pub fn active_language(&self) -> Option<&str> {
        self.active_language.as_deref()
    }

    /// Number of loaded translation keys.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if no translation keys are loaded.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the localized message for `key`, or `default_english` if missing or empty.
    pub fn get(&self, key: &str, default_english: &str) -> String {
        if key.is_empty() {
            return default_english.to_string();
        }
        match self.entries.get(key) {
            Some(val) if !val.is_empty() => val.clone(),
            _ => default_english.to_string(),
        }
    }

    /// Replaces positional placeholders `{0}`, `{1}`, ... without MessageFormat quote stripping.
    pub fn format(&self, key: &str, default_english: &str, args: &[&str]) -> String {
        let mut result = self.get(key, default_english);
        for (idx, arg) in args.iter().enumerate() {
            let placeholder = format!("{{{idx}}}");
            result = result.replace(&placeholder, arg);
        }
        result
    }

    /// Reads contiguous numbered keys (`<prefix>1`, `<prefix>2`, ...), falling back to `defaults`
    /// for missing slots and appending any extra contiguous localized entries beyond `defaults.len()`.
    pub fn get_indexed(&self, prefix: &str, defaults: &[&str]) -> Vec<String> {
        let mut out = Vec::with_capacity(defaults.len());
        for (idx, &fallback) in defaults.iter().enumerate() {
            let key = format!("{prefix}{}", idx + 1);
            out.push(self.get(&key, fallback));
        }
        let mut extra_idx = defaults.len() + 1;
        loop {
            let key = format!("{prefix}{extra_idx}");
            match self.entries.get(&key) {
                Some(val) if !val.is_empty() => {
                    out.push(val.clone());
                    extra_idx += 1;
                }
                _ => break,
            }
        }
        out
    }
}

fn read_configured_language(settings_path: &Path) -> Option<String> {
    if !settings_path.is_file() {
        return None;
    }
    let map = properties::load_file(settings_path).ok()?;
    map.get("Language")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn overlay_toml_file(path: &Path, target: &mut HashMap<String, String>) {
    let Ok(raw) = fs::read_to_string(path) else {
        return;
    };
    let Ok(value) = toml::from_str::<toml::Value>(&raw) else {
        return;
    };
    let Some(root) = value.as_table() else {
        return;
    };
    for (k, v) in root {
        match v {
            toml::Value::String(s) => {
                target.insert(k.clone(), s.clone());
            }
            toml::Value::Table(sub) => {
                for (sk, sv) in sub {
                    if let toml::Value::String(s) = sv {
                        target.insert(sk.clone(), s.clone());
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_and_format_preserve_quotes_and_fallback() {
        let mut map = HashMap::new();
        map.insert("Greeting".into(), "Oi '{0}', tudo bem com {1}?".into());
        let msgs = AiMessages::from_map(map);

        assert_eq!(
            msgs.format("Greeting", "Hi {0}", &["Allan", "você"]),
            "Oi 'Allan', tudo bem com você?"
        );
        assert_eq!(msgs.get("MissingKey", "Fallback"), "Fallback");
        assert_eq!(msgs.get("", "EmptyKeyFallback"), "EmptyKeyFallback");
    }

    #[test]
    fn loads_short_language_fallback_from_temp_dir() {
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("conf");
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::write(conf.join("settings.properties"), "Language=fr-CA\n").unwrap();
        std::fs::write(conf.join("language.properties"), "A=enA\nB=enB\n").unwrap();
        std::fs::write(conf.join("language_fr.properties"), "A=frA\n").unwrap();

        let msgs = AiMessages::load_from_base_dir(dir.path());
        assert_eq!(msgs.active_language(), Some("fr-CA"));
        assert_eq!(msgs.get("A", "def"), "frA");
        assert_eq!(msgs.get("B", "def"), "enB");
    }

    #[test]
    fn loads_real_workspace_pt_br_messages() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let msgs = AiMessages::load_from_base_dir(&base);
        assert_eq!(msgs.active_language(), Some("pt-BR"));
        assert!(!msgs.is_empty());
        assert_eq!(msgs.get("AiLolTipJoinSeparator", " and "), " e ");
    }

    #[test]
    fn toml_locale_overlay_preserves_whitespace_and_overrides_properties() {
        let dir = tempfile::tempdir().unwrap();
        let conf = dir.path().join("conf");
        let locales = conf.join("locales");
        std::fs::create_dir_all(&locales).unwrap();
        std::fs::write(conf.join("settings.properties"), "Language=pt-BR\n").unwrap();
        std::fs::write(
            conf.join("language_pt_BR.properties"),
            "AiLolTipJoinSeparator =  e \nKeepMe = Sim\n",
        )
        .unwrap();
        std::fs::write(
            locales.join("en.toml"),
            "AiLolTipJoinSeparator = \" and \"\nOnlyEn = \"Hello\"\n",
        )
        .unwrap();
        std::fs::write(
            locales.join("pt-BR.toml"),
            "[overrides]\nAiLolTipJoinSeparator = \" e \"\n",
        )
        .unwrap();

        let msgs = AiMessages::load_from_base_dir(dir.path());
        assert_eq!(msgs.get("AiLolTipJoinSeparator", "x"), " e ");
        assert_eq!(msgs.get("KeepMe", "x"), "Sim");
        assert_eq!(msgs.get("OnlyEn", "x"), "Hello");
    }

    #[test]
    fn get_indexed_returns_localized_list_and_falls_back_cleanly() {
        let mut map = HashMap::new();
        map.insert("AiLocalFallback1".into(), "WAVE|One".into());
        map.insert("AiLocalFallback3".into(), "JUMP|Three".into());
        map.insert("AiLocalFallback4".into(), "SIT|Extra".into());
        let msgs = AiMessages::from_map(map);

        let list = msgs.get_indexed("AiLocalFallback", &["def1", "def2", "def3"]);
        assert_eq!(list, vec!["WAVE|One", "def2", "JUMP|Three", "SIT|Extra"]);

        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let en = AiMessages::load_for_language(&base, "en");
        let pt = AiMessages::load_for_language(&base, "pt-BR");
        assert_eq!(en.get_indexed("AiLocalFallback", &[]).len(), 5);
        assert_eq!(pt.get_indexed("AiLocalFallback", &[]).len(), 5);
    }

    #[test]
    fn locale_toml_files_have_identical_non_empty_keys() {
        fn collect_keys(path: &Path) -> std::collections::BTreeMap<String, String> {
            let raw = fs::read_to_string(path).expect("read locale TOML");
            let val: toml::Value = toml::from_str(&raw).expect("parse locale TOML");
            let root = val.as_table().expect("TOML root table");
            let mut out = std::collections::BTreeMap::new();
            for (k, v) in root {
                match v {
                    toml::Value::String(s) => {
                        out.insert(k.clone(), s.clone());
                    }
                    toml::Value::Table(sub) => {
                        for (sk, sv) in sub {
                            let s = sv.as_str().expect("locale entry must be string");
                            assert!(!out.contains_key(sk), "duplicate locale key '{sk}'");
                            out.insert(sk.clone(), s.to_string());
                        }
                    }
                    other => panic!("unexpected TOML value for '{k}': {other:?}"),
                }
            }
            out
        }

        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let en = collect_keys(&base.join("conf/locales/en.toml"));
        let pt = collect_keys(&base.join("conf/locales/pt-BR.toml"));

        let missing_in_pt: Vec<_> = en.keys().filter(|k| !pt.contains_key(*k)).collect();
        let missing_in_en: Vec<_> = pt.keys().filter(|k| !en.contains_key(*k)).collect();
        assert!(
            missing_in_pt.is_empty(),
            "keys missing in pt-BR.toml: {missing_in_pt:?}"
        );
        assert!(
            missing_in_en.is_empty(),
            "keys missing in en.toml: {missing_in_en:?}"
        );
        for (k, v) in en.iter().chain(pt.iter()) {
            assert!(!v.is_empty(), "empty locale value for key '{k}'");
        }
    }
}
