//! WASM entry point for the `extract-isbn` plugin.

fn main() {}

lorebook_plugin_sdk::export_plugin!(lorebook_first_party_plugins::extract_isbn::Plugin);
