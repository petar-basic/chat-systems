use std::sync::LazyLock;

use serde::Serialize;
use serde_json::Value;

const TABLES: &[(&str, &str)] = &[
    ("en", include_str!("../../../locales/en.json")),
    ("ja", include_str!("../../../locales/ja.json")),
];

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

    fn flatten(prefix: &str, node: &Value, out: &mut Vec<(String, String)>) {
        match node {
            Value::Object(map) => map
                .iter()
                .for_each(|(key, child)| flatten(&format!("{prefix}.{key}"), child, out)),
            Value::String(text) => out.push((prefix[1..].to_owned(), text.clone())),
            other => panic!("{prefix} is not text: {other}"),
        }
    }

    fn blanks(text: &str) -> Vec<&str> {
        let mut names: Vec<&str> = text
            .split("{{")
            .skip(1)
            .filter_map(|rest| rest.split_once("}}").map(|(name, _)| name))
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn every_shipped_translation_matches_an_english_word_and_its_blanks() {
        let table = |json: &str| {
            let mut words = Vec::new();
            flatten("", &serde_json::from_str(json).unwrap(), &mut words);
            words
        };
        let english: std::collections::HashMap<_, _> =
            table(super::TABLES[0].1).into_iter().collect();
        for (lang, json) in &super::TABLES[1..] {
            for (key, text) in table(json) {
                let source = english
                    .get(&key)
                    .unwrap_or_else(|| panic!("{lang}: {key} is not in en.json"));
                assert!(!text.trim().is_empty(), "{lang}: {key} is empty");
                assert_eq!(blanks(&text), blanks(source), "{lang}: {key}");
            }
        }
    }

    #[test]
    fn a_japanese_system_reads_japanese() {
        let words = Words::for_locales(super::TABLES, ["ja-JP".to_string()]);
        assert_eq!(words.lang, "ja");
        assert_eq!(words.get("menu.addServer", &[]), "サーバーを追加…");
        assert_eq!(words.count("rail.unread", 1, &[]), "未読 1件");
        assert_eq!(words.count("rail.unread", 3, &[]), "未読 3件");
        let name = r#"<img src=x onerror="alert(1)"> {{count}}"#;
        assert_eq!(
            words.get("remove.title", &[("name", name)]),
            format!("{name} を外しますか?")
        );
    }
}
