use std::sync::LazyLock;

use serde::Serialize;
use serde_json::Value;

const TABLES: &[(&str, &str)] = &[("en", include_str!("../../../locales/en.json"))];

static WORDS: LazyLock<Words> =
    LazyLock::new(|| Words::for_locales(TABLES, sys_locale::get_locales()));

#[derive(Clone, Serialize)]
pub struct Words {
    lang: &'static str,
    own: Value,
    en: Value,
}

impl Words {
    fn for_locales(
        tables: &[(&'static str, &str)],
        locales: impl IntoIterator<Item = String>,
    ) -> Self {
        let lang = pick(tables, locales);
        let parse = |code: &str| {
            tables
                .iter()
                .find(|(c, _)| *c == code)
                .and_then(|(_, json)| serde_json::from_str(json).ok())
                .unwrap_or(Value::Null)
        };
        Self {
            lang,
            own: if lang == "en" {
                Value::Null
            } else {
                parse(lang)
            },
            en: parse("en"),
        }
    }

    pub fn get(&self, key: &str, vars: &[(&str, &str)]) -> String {
        fill(self.find(&[key]).unwrap_or(key), vars)
    }

    pub fn count(&self, key: &str, n: usize, vars: &[(&str, &str)]) -> String {
        let one = format!("{key}_one");
        let other = format!("{key}_other");
        let keys = if n == 1 {
            vec![one.as_str(), other.as_str(), key]
        } else {
            vec![other.as_str(), key]
        };
        let count = n.to_string();
        let mut all = vec![("count", count.as_str())];
        all.extend_from_slice(vars);
        fill(self.find(&keys).unwrap_or(key), &all)
    }

    fn find(&self, keys: &[&str]) -> Option<&str> {
        [&self.own, &self.en]
            .into_iter()
            .find_map(|table| keys.iter().find_map(|key| lookup(table, key)))
    }
}

pub fn words() -> &'static Words {
    &WORDS
}

pub fn get(key: &str, vars: &[(&str, &str)]) -> String {
    WORDS.get(key, vars)
}

pub fn count(key: &str, n: usize, vars: &[(&str, &str)]) -> String {
    WORDS.count(key, n, vars)
}

fn pick(
    tables: &[(&'static str, &str)],
    locales: impl IntoIterator<Item = String>,
) -> &'static str {
    locales
        .into_iter()
        .find_map(|tag| {
            let primary = tag.split(['-', '_', '.']).next()?.to_ascii_lowercase();
            tables
                .iter()
                .find(|(code, _)| *code == primary)
                .map(|(code, _)| *code)
        })
        .unwrap_or("en")
}

fn lookup<'a>(table: &'a Value, key: &str) -> Option<&'a str> {
    key.split('.')
        .try_fold(table, |node, part| node.get(part))?
        .as_str()
}

fn fill(text: &str, vars: &[(&str, &str)]) -> String {
    vars.iter().fold(text.to_owned(), |text, (name, value)| {
        text.replace(&format!("{{{{{name}}}}}"), value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const EN: &str = r#"{
        "menu": { "hide": "Hide", "remove": "Remove {{name}}…" },
        "rail": { "unread_one": "{{count}} unread", "unread_other": "{{count}} unread" }
    }"#;
    const XX: &str = r#"{
        "menu": { "hide": "xx-hide" },
        "rail": { "unread_other": "xx {{count}}" }
    }"#;
    const TABLES: &[(&str, &str)] = &[("en", EN), ("xx", XX)];

    fn words(locales: &[&str]) -> Words {
        Words::for_locales(TABLES, locales.iter().map(|l| l.to_string()))
    }

    #[test]
    fn the_first_system_language_with_a_table_wins() {
        assert_eq!(words(&["xx-YY"]).lang, "xx");
        assert_eq!(words(&["fr-FR", "xx_YY.UTF-8"]).lang, "xx");
        assert_eq!(words(&["fr-FR", "de"]).lang, "en");
        assert_eq!(words(&[]).lang, "en");
    }

    #[test]
    fn a_word_missing_from_the_language_comes_in_english() {
        let words = words(&["xx"]);
        assert_eq!(words.get("menu.hide", &[]), "xx-hide");
        assert_eq!(
            words.get("menu.remove", &[("name", "Acme")]),
            "Remove Acme…"
        );
        assert_eq!(words.get("menu.nothing", &[]), "menu.nothing");
    }

    #[test]
    fn counts_pick_the_language_own_form_before_english() {
        let english = words(&["en-US"]);
        assert_eq!(english.count("rail.unread", 1, &[]), "1 unread");
        assert_eq!(english.count("rail.unread", 3, &[]), "3 unread");
        let other = words(&["xx"]);
        assert_eq!(other.count("rail.unread", 1, &[]), "xx 1");
        assert_eq!(other.count("rail.unread", 3, &[]), "xx 3");
    }

    #[test]
    fn the_shipped_english_table_parses() {
        let words = Words::for_locales(super::TABLES, ["en".to_string()]);
        assert!(words.en.is_object());
        assert_eq!(words.get("remove.confirm", &[]), "Remove");
    }
}
