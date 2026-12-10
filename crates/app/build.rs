// The manifest goes in through a resource script: an absolute
// /MANIFESTINPUT: linker argument breaks when the path holds a comma.
fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.manifest");
    embed_resource::compile("app.rc", embed_resource::NONE).manifest_required().unwrap();
}
