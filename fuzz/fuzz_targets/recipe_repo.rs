//! Exercises the recipe repository descriptor reader.

#![no_main]

use std::fs;

use laft_build::RecipeRepo;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let dir = tempfile::tempdir().expect("a temporary repository directory");
    fs::write(dir.path().join("recipes.stav"), data).expect("a writable descriptor");
    let _ = RecipeRepo::open(dir.path());
});
