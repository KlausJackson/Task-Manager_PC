fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    winresource::WindowsResource::new()
        .set_icon("icons/icon.ico")
        .set("ProductName", "Task Manager")
        .set("FileDescription", "Task Manager")
        .compile()
        .expect("the icon could not be added");
}
