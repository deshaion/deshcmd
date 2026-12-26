fn main() {
    // Cargo provides the target triple to build scripts, including cross builds.
    println!(
        "cargo::rustc-env=VIEWER_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
}
