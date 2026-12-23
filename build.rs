fn main() {
    // Where updates come from: "owner/name" on GitHub. Release builds on GitHub know it by
    // themselves; anywhere else set FROG_REPO, or the build won't look for updates.
    println!("cargo:rerun-if-env-changed=FROG_REPO");
    println!("cargo:rerun-if-env-changed=GITHUB_REPOSITORY");
    let repo = std::env::var("FROG_REPO").or_else(|_| std::env::var("GITHUB_REPOSITORY")).unwrap_or_default();
    println!("cargo:rustc-env=FROG_REPO={repo}");
    // Windows' own files only ever come from Windows' folder. Otherwise a file with the right name
    // next to the installer, say in Downloads, would be run in its place.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    // Only screen readers and their like need this one.
    println!("cargo:rustc-link-arg-bins=/DELAYLOAD:uiautomationcore.dll");
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    println!("cargo:rustc-link-arg-bins=/IGNORE:4199");
    println!("cargo:rerun-if-changed=assets/frog.ico");
    println!("cargo:rerun-if-changed=assets/frog.manifest");
    winresource::WindowsResource::new()
        .set_icon("assets/frog.ico")
        .set_manifest_file("assets/frog.manifest")
        .set("ProductName", "Frog")
        .set("FileDescription", "Frog")
        .set("CompanyName", "Frog")
        .set("OriginalFilename", "frog.exe")
        .compile()
        .expect("embedding the icon and manifest needs the Windows SDK");
}
