//! Indonesian text, or English when the locale asks for it.

/// Pick the text for the current locale.
pub fn tr(id: &'static str, en: &'static str) -> &'static str {
    static ENGLISH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let english = *ENGLISH.get_or_init(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
            .is_some_and(|v| v.starts_with("en"))
    });
    if english {
        en
    } else {
        id
    }
}
