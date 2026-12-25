const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges>
      <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
    </requestedPrivileges></security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>"#;

fn main() {
    println!("cargo:rerun-if-changed=assets/rusthud.ico");
    // Only replay needs these. Some Windows editions come without Media Foundation, and the
    // program must start there too.
    for library in ["mfplat.dll", "d3dcompiler_47.dll"] {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{library}");
    }
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    // Only the name of the symbol file goes into the program, not the folder it was built in.
    println!("cargo:rustc-link-arg-bins=/PDBALTPATH:%_PDB%");
    winresource::WindowsResource::new()
        .set_icon("assets/rusthud.ico")
        .set("ProductName", "RustHUD")
        .set("FileDescription", "RustHUD")
        .set_manifest(MANIFEST)
        .compile()
        .expect("compile Windows resources");
}
