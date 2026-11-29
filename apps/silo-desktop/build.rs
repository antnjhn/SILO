//! Compiles the Slint scenes into Rust at build time.
//!
//! A `.slint` file is the only description of the interface: `slint-build`
//! generates the component types, and no markup, stylesheet or script is loaded
//! at runtime. A compile error in a scene therefore fails the build, which is
//! what keeps the UI and its generated API in step.

fn main() {
    slint_build::compile("ui/app.slint").expect("SILO's Slint scenes must compile");
    println!("cargo:rerun-if-changed=ui");
}
