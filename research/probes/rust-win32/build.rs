// Embeds app.manifest two ways so a build from a folder whose path holds
// a comma exercises both rc.exe (embed-resource) and link.exe
// (/MANIFESTINPUT). PROBE_MANIFEST=link picks the linker route.
fn main() {
    println!("cargo:rerun-if-env-changed=PROBE_MANIFEST");
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=csrc.c");
    cc::Build::new().file("csrc.c").compile("probec");
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    if std::env::var("PROBE_MANIFEST").as_deref() == Ok("link") {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{dir}\\app.manifest");
    } else {
        embed_resource::compile("app.rc", embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
