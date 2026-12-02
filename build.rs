fn main() {
    println!("cargo:rerun-if-changed=assets/icons/bubbletool.ico");
    embed_resource::compile("winres.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("嵌入 Windows 图标资源失败");
}
