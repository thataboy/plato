//! Client side of the reader-hub sync protocol.

pub mod adapters;
pub mod domain;
pub mod ui;
pub mod worker;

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

    #[test]
    fn declared_library_is_not_saved() {
        let mut s: Settings = toml::from_str(
            "[[libraries]]\nname = \"Mine\"\npath = \"/books\"\n[reader-hub]\nurl = \"https://h\"\n",
        )
        .unwrap();
        super::ui::declare_library(&mut s);
        super::ui::declare_library(&mut s);
        assert_eq!(s.libraries.len(), 2);
        let saved = toml::to_string(&s).unwrap();
        assert!(saved.contains("Mine") && !saved.contains("Reader hub"), "{saved}");

        s.libraries.remove(0);
        assert!(!toml::to_string(&s).unwrap().contains("[[libraries]]"));
    }
}
