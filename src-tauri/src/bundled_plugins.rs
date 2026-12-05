//! First-party plugin artifacts embedded in the desktop binary.
//!
//! The files under `plugins/bundled/` are produced by `tools/build-plugins.sh`
//! and committed. Embedding them keeps the app usable without a separate
//! download step; installation still writes them to the user plugin directory.

use lorebook_wasm::BundledPlugin;

macro_rules! bundled {
    ($id:literal) => {
        BundledPlugin {
            id: $id,
            manifest: include_str!(concat!("../../plugins/bundled/", $id, ".toml")),
            wasm: include_bytes!(concat!("../../plugins/bundled/", $id, ".wasm"))
                as &'static [u8],
        }
    };
}

pub fn all() -> Vec<BundledPlugin> {
    vec![
        bundled!("duplicate-audit"),
        bundled!("count-pages"),
        bundled!("quality-check"),
        bundled!("extract-isbn"),
        bundled!("reading-list"),
        bundled!("clean-metadata"),
        bundled!("author-book-count"),
        bundled!("manage-series"),
        bundled!("import-list"),
        bundled!("reading-goal"),
    ]
}
