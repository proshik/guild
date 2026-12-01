//! The terminal core's native process metadata, compiled with the existing C
//! toolchain. The grammars stay in the desktop crate's build script.

fn main() {
    println!("cargo:rerun-if-changed=src/process_generation.c");
    cc::Build::new()
        .file("src/process_generation.c")
        .compile("guild_process_generation");
}
