//! WASM entry point for the `count-pages` plugin.

fn main() {}

lorebook_plugin_sdk::export_plugin!(lorebook_first_party_plugins::count_pages::Plugin);
