//! WASM entry point for the `duplicate-audit` plugin.

fn main() {}

lorebook_plugin_sdk::export_plugin!(lorebook_first_party_plugins::duplicate_audit::Plugin);
