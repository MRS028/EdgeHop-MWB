// Copyright (C) 2026-2027 Md. Rifat Sheikh
// SPDX-License-Identifier: GPL-3.0-or-later
fn main() {
    println!("cargo:rerun-if-changed=assets");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/edgehop.ico")
            .set_manifest_file("assets/edgehop.manifest")
            .set("ProductName", "EdgeHop")
            .set("CompanyName", "Md. Rifat Sheikh")
            .set("LegalCopyright", "Copyright (C) 2026-2027 Md. Rifat Sheikh. GNU GPL v3 or later.")
            .set("FileDescription", "EdgeHop: one mouse, keyboard and clipboard for two PCs");
        r.compile().expect("resource compiler");
    }
}
