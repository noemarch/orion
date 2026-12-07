//! Project-scoped preference overrides and their inheritance.
//!
//! The preferences document keeps one environment-wide `settings` object and a
//! `projectOverrides` map from an absolute project path to that project's own
//! settings. A reader resolves a project by starting from the environment
//! settings and laying the project's override on top, so leaving a key out of
//! an override inherits the environment value instead of resetting it.
//!
//! The built-in defaults are the shell's (`orion_ui`'s `Preferences::default`);
//! this module owns the two tiers the engine can see.

use serde_json::{json, Map, Value};

/// The top-level key holding per-project overrides.
pub const PROJECT_OVERRIDES: &str = "projectOverrides";

/// A path is usable as an override key when it is non-empty, bounded, and free
/// of control characters. Absolute paths are the norm but are not required, so
/// a test or a remote client can name the same folder the session reports.
pub fn sanitize_project(project: &str) -> Option<&str> {
    let project = project.trim();
    if project.is_empty() || project.len() > 4096 || project.chars().any(char::is_control) {
        None
    } else {
        Some(project)
    }
}

/// The override stored for `project`, if any.
pub fn override_for<'a>(preferences: &'a Value, project: &str) -> Option<&'a Value> {
    let project = sanitize_project(project)?;
    preferences
        .get(PROJECT_OVERRIDES)?
        .get(project)
        .filter(|value| value.is_object())
}

/// The settings one project reads: the environment settings, then that
/// project's override on top. Object values merge one level deep (a project
/// that overrides `alerts` changes only the keys it names); every other value
/// replaces the environment value whole.
pub fn effective(preferences: &Value, project: Option<&str>) -> Value {
    let mut settings = preferences
        .get("settings")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(over) = project.and_then(|project| override_for(preferences, project)) {
        if let Some(over) = over.as_object() {
            for (key, value) in over {
                let merged = match (settings.get(key), value) {
                    (Some(Value::Object(base)), Value::Object(over)) => {
                        let mut merged = base.clone();
                        for (inner, value) in over {
                            merged.insert(inner.clone(), value.clone());
                        }
                        Value::Object(merged)
                    }
                    _ => value.clone(),
                };
                settings.insert(key.clone(), merged);
            }
        }
    }
    Value::Object(settings)
}

/// Store `patch` as `project`'s override, keeping every other project and the
/// environment settings untouched. Returns `false` when the project is not a
/// usable key; the document is left unchanged then.
pub fn put_override(preferences: &mut Value, project: &str, patch: &Map<String, Value>) -> bool {
    let Some(project) = sanitize_project(project) else {
        return false;
    };
    if !preferences.is_object() {
        *preferences = Value::Object(Map::new());
    }
    let document = preferences
        .as_object_mut()
        .expect("an object was just ensured");
    let overrides = document
        .entry(PROJECT_OVERRIDES.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !overrides.is_object() {
        *overrides = Value::Object(Map::new());
    }
    let overrides = overrides
        .as_object_mut()
        .expect("an object was just ensured");
    let entry = overrides
        .entry(project.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    let entry = entry.as_object_mut().expect("an object was just ensured");
    for (key, value) in patch {
        entry.insert(key.clone(), value.clone());
    }
    true
}

/// Forget one project's override entirely (the reader's "Reset all").
pub fn clear_override(preferences: &mut Value, project: &str) -> bool {
    let Some(project) = sanitize_project(project) else {
        return false;
    };
    preferences
        .get_mut(PROJECT_OVERRIDES)
        .and_then(Value::as_object_mut)
        .and_then(|overrides| overrides.remove(project))
        .is_some()
}

/// Replace `project`'s override with exactly `patch`. The project scope writes
/// only the keys that differ from the environment settings, so replacing keeps
/// an inherited key from staying pinned at an old value; an empty patch clears
/// the entry entirely. Returns `false` for an unusable project key.
pub fn replace_override(
    preferences: &mut Value,
    project: &str,
    patch: &Map<String, Value>,
) -> bool {
    let Some(project) = sanitize_project(project) else {
        return false;
    };
    clear_override(preferences, project);
    if patch.is_empty() {
        return true;
    }
    put_override(preferences, project, patch)
}

/// How many keybinding rules one document keeps.
pub const MAX_KEYBINDINGS: usize = 500;

/// Keep the keybinding rules that are usable: an object with non-empty,
/// control-free `key` and `command` strings, and an optional `when` string.
/// Invalid rules are dropped, as the reference does; a non-array is refused.
pub fn sanitize_keybindings(value: &Value) -> Option<Value> {
    let rules = value.as_array()?;
    let mut kept = Vec::new();
    for rule in rules.iter().take(MAX_KEYBINDINGS) {
        let Some(rule) = rule.as_object() else {
            continue;
        };
        let field = |name: &str| {
            rule.get(name)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
        };
        let (Some(key), Some(command)) = (field("key"), field("command")) else {
            continue;
        };
        let mut kept_rule = Map::new();
        kept_rule.insert("key".to_string(), json!(key));
        kept_rule.insert("command".to_string(), json!(command));
        if let Some(when) = field("when") {
            kept_rule.insert("when".to_string(), json!(when));
        }
        kept.push(Value::Object(kept_rule));
    }
    Some(Value::Array(kept))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn patch(value: Value) -> Map<String, Value> {
        value.as_object().cloned().expect("an object")
    }

    #[::core::prelude::v1::test]
    fn inheritance_is_project_override_then_environment() {
        let mut preferences = json!({
            "revision": 3,
            "settings": {
                "theme": "dark",
                "density": "compact",
                "terminalFontSize": 14,
                "alerts": { "input": true, "done": "long" }
            }
        });
        assert!(put_override(
            &mut preferences,
            "C:/work/orion",
            &patch(json!({ "theme": "light", "alerts": { "done": "off" } }))
        ));
        let project = effective(&preferences, Some("C:/work/orion"));
        // The project wins where it speaks, the environment fills the rest,
        // and an object override merges instead of replacing.
        assert_eq!(project["theme"], json!("light"));
        assert_eq!(project["density"], json!("compact"));
        assert_eq!(project["terminalFontSize"], json!(14));
        assert_eq!(project["alerts"], json!({ "input": true, "done": "off" }));
        // Another project, and no project, read the environment settings.
        assert_eq!(
            effective(&preferences, Some("C:/other"))["theme"],
            json!("dark")
        );
        assert_eq!(effective(&preferences, None)["theme"], json!("dark"));
        println!("QA inheritance: project override > environment setting");
    }

    #[::core::prelude::v1::test]
    fn a_bad_project_key_is_refused_and_the_document_is_unchanged() {
        let mut preferences = json!({ "settings": { "theme": "dark" } });
        let before = preferences.clone();
        assert!(!put_override(
            &mut preferences,
            "  ",
            &patch(json!({ "theme": "light" }))
        ));
        assert!(!put_override(
            &mut preferences,
            "bad\u{1}path",
            &patch(json!({ "theme": "light" }))
        ));
        assert_eq!(preferences, before);
        assert!(override_for(&preferences, "").is_none());
        println!("QA inheritance: a blank or control-character project is refused");
    }

    #[::core::prelude::v1::test]
    fn an_override_can_be_cleared_without_touching_others() {
        let mut preferences = json!({ "settings": {} });
        assert!(put_override(
            &mut preferences,
            "a",
            &patch(json!({ "theme": "light" }))
        ));
        assert!(put_override(
            &mut preferences,
            "b",
            &patch(json!({ "theme": "dark" }))
        ));
        assert!(clear_override(&mut preferences, "a"));
        assert!(override_for(&preferences, "a").is_none());
        assert!(override_for(&preferences, "b").is_some());
        assert!(!clear_override(&mut preferences, "a"));
        println!("QA inheritance: reset clears one project only");
    }

    #[::core::prelude::v1::test]
    fn keybinding_rules_are_kept_only_when_usable() {
        let rules = json!([
            { "key": "mod+g", "command": "terminal.toggle" },
            { "key": "", "command": "empty.key" },
            { "key": "mod+j", "command": "terminal.toggle", "when": "terminalOpen" },
            "not a rule"
        ]);
        let kept = sanitize_keybindings(&rules).expect("an array");
        assert_eq!(
            kept,
            json!([
                { "key": "mod+g", "command": "terminal.toggle" },
                { "key": "mod+j", "command": "terminal.toggle", "when": "terminalOpen" }
            ])
        );
        assert!(sanitize_keybindings(&json!("nope")).is_none());
        println!("QA keybindings: usable rules kept, junk dropped");
    }

    #[::core::prelude::v1::test]
    fn a_malformed_overrides_field_is_replaced_not_trusted() {
        let mut preferences = json!({ "settings": {}, PROJECT_OVERRIDES: "not a map" });
        assert!(put_override(
            &mut preferences,
            "p",
            &patch(json!({ "theme": "light" }))
        ));
        assert_eq!(
            preferences[PROJECT_OVERRIDES],
            json!({ "p": { "theme": "light" } })
        );
        println!("QA inheritance: a malformed projectOverrides value is replaced");
    }
}
