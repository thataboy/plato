//! Client side of the reader-hub sync protocol.

pub mod position;
pub mod state;
pub mod sync;
pub mod wire;

#[cfg(test)]
mod tests {
    use crate::settings::Settings;

    #[test]
    fn settings_without_section_are_unchanged() {
        let s: Settings = toml::from_str("").unwrap();
        assert!(s.reader_hub.is_none());
        assert!(!toml::to_string(&s).unwrap().contains("reader-hub"));

        let s: Settings =
            toml::from_str("[reader-hub]\nurl = \"https://h\"\ntoken = \"t\"\n").unwrap();
        let rh = s.reader_hub.unwrap();
        assert_eq!(rh.url, "https://h");
        assert_eq!(rh.library_path.to_str(), Some("/mnt/onboard/.reader-hub"));
    }
}
