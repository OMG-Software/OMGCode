//! Give the `omgcode` program an 8 MiB main-thread stack on Windows, the size
//! Linux gives by default. Windows gives a main thread 1 MiB, and a debug
//! build of the derived command-line parser for every subcommand needs more
//! than that: `omgcode --help` overflowed it once the worktree commands were
//! added (ADR-0164). Nothing changes on other platforms.

fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os == "windows" && env == "msvc" {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
