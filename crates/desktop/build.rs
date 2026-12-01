//! Native process metadata and grammars compiled with the existing C toolchain.
//!
//! Two of the grammars GLD-009.1 needs publish crates pinned to tree-sitter
//! 0.20 or 0.21, and cargo refuses to resolve two versions of a crate that
//! declares `links = "tree-sitter"`. The grammar itself is version-agnostic —
//! the crate's manifest is stale — so the parser is vendored by
//! `scripts/vendor-grammars.py` and built here. The terminal C helper moved to
//! the `guild-terminal` build script with the core (GLD-009).

use std::path::Path;

/// Every vendored grammar: the directory under `vendor/`, and the name
/// the static library takes.
const VENDORED: &[&str] = &["tree-sitter-dockerfile", "tree-sitter-kotlin"];

fn main() {
    for grammar in VENDORED {
        let source = Path::new("vendor").join(grammar).join("src");
        println!("cargo:rerun-if-changed={}", source.display());
        let mut build = cc::Build::new();
        build.include(&source).file(source.join("parser.c"));
        let scanner = source.join("scanner.c");
        if scanner.is_file() {
            build.file(scanner);
        }
        build.warnings(false).compile(grammar);
    }
}
