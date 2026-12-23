fn main() {
    // Where updates come from: "owner/name" on GitHub. Release builds on GitHub know it by
    // themselves; anywhere else set FROG_REPO, or the build won't look for updates.
    println!("cargo:rerun-if-env-changed=FROG_REPO");
    println!("cargo:rerun-if-env-changed=GITHUB_REPOSITORY");
    let repo = std::env::var("FROG_REPO").or_else(|_| std::env::var("GITHUB_REPOSITORY")).unwrap_or_default();
    println!("cargo:rustc-env=FROG_REPO={repo}");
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
