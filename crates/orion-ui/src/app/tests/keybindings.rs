use crate::app::{
    parse_search_keys, saved_keys_for_command, saved_search_keys, DEFAULT_NEXT_LENS_KEYS,
    DEFAULT_PREVIOUS_LENS_KEYS, DEFAULT_TOGGLE_SIDEBAR_KEYS, FOCUS_SEARCH_COMMAND,
    NEXT_LENS_COMMAND, PREVIOUS_LENS_COMMAND, TOGGLE_SIDEBAR_COMMAND,
};
use serde_json::json;

#[::core::prelude::v1::test]
fn saved_search_keys_override_the_defaults() {
    assert_eq!(
        parse_search_keys(" / , ctrl-k ,, / "),
        vec!["/".to_string(), "ctrl-k".to_string()]
    );
    let document = json!({ "keybindings": [
        { "key": "ctrl-p", "command": FOCUS_SEARCH_COMMAND },
        { "key": "ctrl-j", "command": "other.command" }
    ]});
    assert_eq!(saved_search_keys(&document), vec!["ctrl-p".to_string()]);
    assert_eq!(
        saved_search_keys(&json!({})),
        vec!["/".to_string(), "ctrl-k".to_string()]
    );
    println!("QA keybindings: saved rules replace the default search keys");
}

#[::core::prelude::v1::test]
fn saved_shell_keys_override_their_defaults() {
    let document = json!({ "keybindings": [
        { "key": "ctrl-.", "command": NEXT_LENS_COMMAND },
        { "key": "ctrl-j", "command": "other.command" }
    ]});
    assert_eq!(
        saved_keys_for_command(&document, NEXT_LENS_COMMAND, &DEFAULT_NEXT_LENS_KEYS),
        vec!["ctrl-.".to_string()],
        "a saved rule replaces the next-lens default"
    );
    assert_eq!(
        saved_keys_for_command(
            &document,
            TOGGLE_SIDEBAR_COMMAND,
            &DEFAULT_TOGGLE_SIDEBAR_KEYS
        ),
        vec!["ctrl-b".to_string()],
        "a command with no rule keeps its default"
    );
    assert_eq!(
        saved_keys_for_command(
            &json!({}),
            PREVIOUS_LENS_COMMAND,
            &DEFAULT_PREVIOUS_LENS_KEYS
        ),
        vec!["ctrl-shift-tab".to_string()],
        "no document at all still yields the shipped defaults"
    );
}
