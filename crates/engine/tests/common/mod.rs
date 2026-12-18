//! Helpers shared by the integration tests.

use inverso_gpu::GpuContext;

/// The GPU for a comparison test, or `None` (the test skips itself and
/// passes) when no usable GPU is present. With `INVERSO_REQUIRE_GPU=1` a
/// missing GPU fails the test, so a machine that must have one cannot
/// skip the comparison silently.
pub fn usable_gpu() -> Option<GpuContext> {
    match GpuContext::new() {
        Ok(gpu) => Some(gpu),
        Err(error) if std::env::var("INVERSO_REQUIRE_GPU").is_ok_and(|value| value == "1") => {
            panic!("INVERSO_REQUIRE_GPU=1, but there is no usable GPU: {error}")
        }
        Err(error) => {
            eprintln!("skipped: no usable GPU ({error})");
            None
        }
    }
}
