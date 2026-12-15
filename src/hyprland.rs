//! Small Hyprland IPC integration for the detached call window.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::time::Duration;

const POP_OUT_TITLE_SUFFIX: &str = " — WhatZap Desktop";
const RULE_NAME: &str = "whatzap-call-popout-floating";

/// Prepares Hyprland to float the next detached call window.
///
/// Current Hyprland releases accept runtime Lua window rules. Older releases
/// fall back to watching the open-window event and floating the matching
/// window by address.
pub(crate) fn prepare_call_popout() {
    let Some(class) = app_class() else {
        return;
    };

    let _ = register_runtime_rule(&class);

    // Reassert the floating state on the matching open-window event in case
    // the runtime rule API or its class match is unavailable.
    watch_for_call_popout();
}

fn app_class() -> Option<String> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
    if !crate::app::hyprland(
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some(),
        desktop.as_deref(),
    ) {
        return None;
    }

    Some(fastframe_desktop::desktop_entry("zapfast"))
}

fn register_runtime_rule(class: &str) -> bool {
    let Some(code) = runtime_rule_code(class) else {
        return false;
    };
    let Ok(output) = Command::new("hyprctl").args(["eval", &code]).output() else {
        return false;
    };

    output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "ok"
}

fn runtime_rule_code(class: &str) -> Option<String> {
    let class_pattern = format!("^{}$", regex_literal(class));
    let class_literal = lua_string_literal(&class_pattern)?;
    let title_literal = lua_string_literal(&format!(".*{POP_OUT_TITLE_SUFFIX}$"))?;
    Some(format!(
        "hl.window_rule({{ name = \"{RULE_NAME}\", match = {{ class = {class_literal}, initial_title = {title_literal} }}, float = true }})"
    ))
}

fn regex_literal(value: &str) -> String {
    let mut literal = String::with_capacity(value.len());
    for character in value.chars() {
        if matches!(
            character,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|'
        ) {
            literal.push('\\');
        }
        literal.push(character);
    }
    literal
}

fn lua_string_literal(value: &str) -> Option<String> {
    if value.chars().any(char::is_control) {
        return None;
    }

    let mut literal = String::with_capacity(value.len() + 2);
    literal.push('"');
    for character in value.chars() {
        if matches!(character, '\\' | '"') {
            literal.push('\\');
        }
        literal.push(character);
    }
    literal.push('"');
    Some(literal)
}

fn watch_for_call_popout() {
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return;
    };
    let Ok(signature) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE") else {
        return;
    };
    let socket_path = std::path::PathBuf::from(runtime)
        .join("hypr")
        .join(signature)
        .join(".socket2.sock");
    let Ok(stream) = UnixStream::connect(socket_path) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));

    let _ = std::thread::Builder::new()
        .name("whatzap-hyprland-call-popout".to_owned())
        .spawn(move || {
            let reader = BufReader::new(stream);
            for event in reader.lines() {
                let Ok(event) = event else {
                    break;
                };
                let Some(address) = popout_window_address(&event) else {
                    continue;
                };

                if !dispatch_window("setfloating", &format!("address:{address}")) {
                    log::debug!("[CALL] Hyprland did not float the pop-out window");
                }
                break;
            }
        });
}

fn dispatch_window(dispatcher: &str, args: &str) -> bool {
    Command::new("hyprctl")
        .args(["dispatch", dispatcher, args])
        .output()
        .is_ok_and(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "ok"
        })
}

fn popout_window_address(event: &str) -> Option<&str> {
    let payload = event.strip_prefix("openwindow>>")?;
    let mut fields = payload.splitn(4, ',');
    let address = fields.next()?;
    let _workspace = fields.next()?;
    let _window_class = fields.next()?;
    let title = fields.next()?;
    if !title.ends_with(POP_OUT_TITLE_SUFFIX) {
        return None;
    }
    let hex_address = address.strip_prefix("0x")?;
    if hex_address.is_empty() || !hex_address.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_rule_matches_the_exact_app_class_and_call_window_title() {
        assert_eq!(
            runtime_rule_code("org.zapfast.App").as_deref(),
            Some(
                r#"hl.window_rule({ name = "whatzap-call-popout-floating", match = { class = "^org\\.zapfast\\.App$", initial_title = ".* — WhatZap Desktop$" }, float = true })"#
            )
        );
        assert!(runtime_rule_code("zapfast\nwindow").is_none());
    }

    #[test]
    fn runtime_rule_string_escaping_keeps_user_text_inside_a_lua_string() {
        assert_eq!(
            lua_string_literal("a\\b\"c").as_deref(),
            Some(r#""a\\b\"c""#)
        );
        assert_eq!(regex_literal("app.name[1]"), r"app\.name\[1\]");
    }

    #[test]
    fn only_valid_popout_open_events_match_the_fallback() {
        assert_eq!(
            popout_window_address(
                "openwindow>>0x123abc,2,org.zapfast.App,Contact — WhatZap Desktop"
            ),
            Some("0x123abc")
        );
        assert_eq!(
            popout_window_address("openwindow>>0x123,2,org.zapfast.App,Other window"),
            None
        );
        assert_eq!(
            popout_window_address(
                "openwindow>>0xZZZ,2,org.zapfast.App,Call — WhatZap Desktop"
            ),
            None
        );
        assert_eq!(
            popout_window_address(
                "activewindow>>0x123,2,org.zapfast.App,Call — WhatZap Desktop"
            ),
            None
        );
    }
}
