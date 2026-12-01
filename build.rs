fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut resource = winres::WindowsResource::new();
    resource.set_icon("assets/icon.ico");
    if let Err(error) = resource.compile() {
        println!("cargo:warning=app icon was not embedded: {error}");
    }
}
