use std::{env, fs, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-env-changed=SOLANA_PROGRAM_ID");
    let id = env::var("SOLANA_PROGRAM_ID")
        .unwrap_or_else(|_| "EMmAFvgH4LKH4ZR3y8Q4CTogZuH9mSWNVkiTvkuK57Aa".into());
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("program_id.rs");
    fs::write(path, format!("declare_id!({id:?});")).unwrap();
}
