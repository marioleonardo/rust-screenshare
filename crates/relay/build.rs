//! Incorpora la pagina web nel binario, se è stata compilata con scripts/web.sh.

use std::{env, fs, path::Path};

fn main() {
    let dist = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../web/dist");
    println!("cargo:rerun-if-changed={}", dist.display());
    let mut list = String::from("&[\n");
    if let Ok(dir) = fs::read_dir(&dist) {
        let mut files: Vec<_> = dir.flatten().map(|f| f.path()).filter(|p| p.is_file()).collect();
        files.sort();
        for f in files {
            println!("cargo:rerun-if-changed={}", f.display());
            let name = f.file_name().unwrap().to_string_lossy();
            list += &format!("({name:?}, include_bytes!({:?}) as &[u8]),\n", f.canonicalize().unwrap());
        }
    }
    list.push(']');
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("files.rs"), list).unwrap();
}
