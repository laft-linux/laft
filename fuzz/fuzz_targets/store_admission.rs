//! Exercises the versioned admission policy decoder and round-trip.

#![no_main]

use laft_build::view::StoreAdmission;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(policy) = StoreAdmission::from_json(data) {
        let bytes = policy.to_json().expect("the policy serializes");
        assert_eq!(StoreAdmission::from_json(&bytes).unwrap(), policy);
    }
});
