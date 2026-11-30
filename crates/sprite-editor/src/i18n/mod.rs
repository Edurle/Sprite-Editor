//! The editor's copy in two languages, on Ely's `I18n` global.
//!
//! Nothing stores a translated string: every view looks its words up as it renders, so a
//! switch of language reaches everything at once.

pub mod en_us;
pub mod zh_cn;

use ely_core::i18n::I18n;
use gpui::{App, SharedString};

/// Simplified Chinese.
pub const ZH_CN: &str = "zh-CN";
/// English.
pub const EN_US: &str = "en-US";

/// The first parts of the editor's keys; a string literal that starts with one is a key.
const PREFIXES: [&str; 27] = [
    "app.",
    "toolbar.",
    "status.",
    "welcome.",
    "error.",
    "info.",
    "panel.",
    "menu.",
    "tools.",
    "background.",
    "slice.",
    "props.",
    "export.",
    "brush.",
    "frame.",
    "frames.",
    "anim.",
    "timeline.",
    "onion.",
    "palette.",
    "batch.",
    "project.",
    "pack.",
    "leave.",
    "gen.",
    "ai.",
    "parts.",
];

/// Installs both catalogs and shows `locale`, or the system's language when that is `None` or unknown.
pub fn install(cx: &mut App, locale: Option<&str>) {
    let locale = match locale {
        Some(tag @ (ZH_CN | EN_US)) => tag,
        _ => crate::settings::system_locale(),
    };
    log::info!("i18n: showing {locale}");
    cx.set_global(
        I18n::new(locale)
            .catalog(EN_US, en_us::TABLE)
            .catalog(ZH_CN, zh_cn::TABLE),
    );
}

/// The message for `key` in the shown language.
pub fn text(cx: &App, key: &str) -> SharedString {
    cx.global::<I18n>().text(key, &[])
}

/// The message for `key`, each `{name}` filled from `args`.
pub fn text_with(cx: &App, key: &str, args: &[(&str, &str)]) -> SharedString {
    cx.global::<I18n>().text(key, args)
}

/// The shown language.
pub fn locale(cx: &App) -> &'static str {
    cx.global::<I18n>().locale().tag
}

/// Shows the other language in every window.
pub fn toggle(cx: &mut App) {
    I18n::set_locale(other(locale(cx)), cx);
}

/// Whether a string literal is one of the editor's keys.
pub fn is_key(text: &str) -> bool {
    PREFIXES.iter().any(|prefix| {
        text.strip_prefix(prefix).is_some_and(|name| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
    })
}

/// The editor's language for a system locale such as `zh_CN.UTF-8`: Chinese when it starts with `zh`, else English.
pub fn locale_of(speak: &str) -> &'static str {
    if speak.starts_with("zh") {
        ZH_CN
    } else {
        EN_US
    }
}

/// The language that is not `tag`.
pub fn other(tag: &str) -> &'static str {
    if tag == ZH_CN {
        EN_US
    } else {
        ZH_CN
    }
}
