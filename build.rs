fn main() {
    println!("cargo:rerun-if-changed=assets/vka.ico");
    winresource::WindowsResource::new()
        .set_icon("assets/vka.ico")
        .set("FileDescription", "VKA • VKAudio")
        .set("ProductName", "VKA")
        .set("OriginalFilename", "VKA.exe")
        .compile()
        .expect("Windows SDK resource compiler");
}
