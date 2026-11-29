//! The shipped keyboard layouts are well formed and no wider than the English one.

use plato_core::helpers::load_json;
use plato_core::view::keyboard::Layout;
use std::collections::BTreeSet;
use std::path::Path;

fn layout(name: &str) -> Layout {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../keyboard-layouts");
    load_json(dir.join(format!("{name}.json"))).unwrap()
}

/// Padding included, as the keyboard sizes its keys.
fn max_width(l: &Layout) -> f32 {
    l.widths
        .iter()
        .map(|r| (r.len() + 1) as f32 * 0.06 + r.iter().sum::<f32>())
        .fold(0.0, f32::max)
}

fn outputs(l: &Layout) -> BTreeSet<char> {
    l.outputs.iter().flatten().flatten().copied().collect()
}

#[test]
fn layouts_are_well_formed() {
    let english = max_width(&layout("english"));
    for name in ["english", "russian", "francais"] {
        let l = layout(name);
        assert_eq!(l.keys.len(), l.widths.len(), "{name}");
        for (i, keys) in l.keys.iter().enumerate() {
            assert_eq!(keys.len(), l.widths[i].len(), "{name} row {i}");
            let slots = keys.iter().filter(|k| k.is_variable_output()).count();
            for page in &l.outputs {
                let outs = page.get(i).map_or(0, Vec::len);
                assert_eq!(outs, slots, "{name} row {i}");
            }
        }
        assert!(max_width(&l) <= english + 1e-4, "{name} is wider than english");
    }
}

#[test]
fn francais_loses_nothing_from_english() {
    let fr = outputs(&layout("francais"));
    let missing: String = outputs(&layout("english"))
        .into_iter()
        .filter(|c| !fr.contains(c))
        .collect();
    assert_eq!(missing, "");
    for c in "éèêëàâçùûüîïôœæ«»’…".chars() {
        assert!(fr.contains(&c), "{c}");
    }
}
