//! The whole parser behind C functions, for comparing sizes with the library in `blood/probe`.
//!
//! One function reads a package and visits everything in it, so nothing of the parser can be left
//! out, and its result must be the same number as Blood's.

#[cfg(not(feature = "empty-probe"))]
#[path = "bin/decode-speed/canon.rs"]
mod canon;
#[cfg(not(feature = "empty-probe"))]
#[allow(dead_code)]
#[path = "bin/canonical-dump/model.rs"]
mod model;
#[cfg(not(feature = "empty-probe"))]
#[allow(dead_code)]
#[path = "bin/decode-speed/visit.rs"]
mod visit;

#[cfg(not(feature = "empty-probe"))]
fn visit_all(input: &[u8]) -> u64 {
    let mut canon = canon::Canon::default();
    match uasset_parser::Package::parse(input) {
        Ok(package) => {
            visit::visit_header(&mut canon, input, &package);
            visit::decode(input, &package, None, |decoded| {
                visit::visit(&mut canon, &decoded);
            });
        }
        Err(_) => canon.null(),
    }
    canon.sum()
}

/// What a language brings along before there is any parser.
#[cfg(feature = "empty-probe")]
fn visit_all(input: &[u8]) -> u64 {
    std::hint::black_box(input.to_vec()).len() as u64
}

/// Reads the package `times` times, visits its header and every export, and returns the folded
/// number. A package that is refused counts as one null.
///
/// # Safety
/// `input` points to `len` bytes that nobody changes during the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn uasset_visit(input: *const u8, len: usize, times: u32) -> u64 {
    // SAFETY: the caller's promise above.
    let input = unsafe { std::slice::from_raw_parts(input, len) };
    (0..times).fold(0, |_, _| visit_all(input))
}

/// Room for an input in WebAssembly memory. It is never given back.
#[unsafe(no_mangle)]
pub extern "C" fn uasset_alloc(len: usize) -> *mut u8 {
    Box::leak(vec![0; len].into_boxed_slice()).as_mut_ptr()
}
