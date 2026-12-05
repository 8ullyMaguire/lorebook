//! WASM entry point for the `author-book-count` plugin.

fn main() {}

lorebook_plugin_sdk::export_plugin!(lorebook_first_party_plugins::author_book_count::Plugin);
