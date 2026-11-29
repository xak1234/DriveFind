fn main() {
    for file in [
        "drivefind.rc",
        "assets/drivefind.ico",
        "assets/file.ico",
        "assets/folder.ico",
        "assets/app.manifest",
    ] {
        println!("cargo:rerun-if-changed={file}");
    }
    embed_resource::compile("drivefind.rc", embed_resource::NONE)
        .manifest_required()
        .expect("Windows resources require the Windows SDK resource compiler");
}
