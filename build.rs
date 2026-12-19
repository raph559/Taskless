//! Embeds the Taskless icon in the executable, so the dock, File Explorer
//! and Task Manager show the logo (a first-run window showed a blank one).
//! The GNU toolchain links `assets/taskless-icon.o`, the icon compiled
//! once with `windres --target=pe-x86-64 -O coff -i assets/taskless.rc -o
//! assets/taskless-icon.o` (run it again after changing the icon), so a
//! build needs no resource compiler.

fn main() {
    println!("cargo:rerun-if-changed=assets/taskless-icon.o");
    let gnu = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu");
    let x64 = std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64");
    if gnu && x64 {
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it");
        println!("cargo:rustc-link-arg-bins={dir}/assets/taskless-icon.o");
    }
}
