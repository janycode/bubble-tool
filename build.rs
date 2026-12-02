fn main() {
    println!("cargo:rerun-if-changed=assets/icons/bubbletool.ico");
    embed_resource::compile("winres.rc", embed_resource::NONE);
}
