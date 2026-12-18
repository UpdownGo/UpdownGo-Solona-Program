use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=config/dex-v1.json");
    let legacy: serde_json::Value = serde_json::from_str(include_str!("config/dex-v1.json"))
        .expect("invalid frozen DEX manifest");
    let address = |v: &serde_json::Value| v.as_str().expect("expected a base58 address").to_owned();
    println!("cargo:rustc-env=DEX_V1_QUOTE={}", address(&legacy["quote"]));
    println!(
        "cargo:rustc-env=DEX_V1_QUOTE_DECIMALS={}",
        legacy["quoteDecimals"]
    );
    for (i, rate) in legacy["rates"].as_array().unwrap().iter().enumerate() {
        println!("cargo:rustc-env=DEX_V1_RATE_{i}={}", address(rate));
    }
    for route in legacy["routes"].as_array().unwrap() {
        let kind = route["kind"].as_u64().unwrap();
        println!(
            "cargo:rustc-env=DEX_V1_{kind}_POOL={}",
            address(&route["pool"])
        );
        println!(
            "cargo:rustc-env=DEX_V1_{kind}_BASE={}",
            address(&route["base"])
        );
        println!(
            "cargo:rustc-env=DEX_V1_{kind}_DECIMALS={}",
            route["decimals"]
        );
    }
    println!("cargo:rerun-if-env-changed=SOLANA_PRICING_PROGRAM_ID");
    let id = env::var("SOLANA_PRICING_PROGRAM_ID")
        .unwrap_or_else(|_| "72nhBu2YkXmXy5DFEdX1QEMcXjwnDoUcMA2WDzetRMxk".to_owned());
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("program_id.rs");
    println!("cargo:rerun-if-env-changed=SOLANA_PROGRAM_ID");
    let main = env::var("SOLANA_PROGRAM_ID")
        .unwrap_or_else(|_| "EMmAFvgH4LKH4ZR3y8Q4CTogZuH9mSWNVkiTvkuK57Aa".to_owned());
    fs::write(
        path,
        format!("declare_id!({id:?}); pub const MAIN_PROGRAM: Pubkey = pubkey!({main:?});"),
    )
    .unwrap();
}
