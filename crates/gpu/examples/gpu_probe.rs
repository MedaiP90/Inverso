//! Prints the GPU that the pipeline would use, or why there is none.
fn main() {
    match inverso_gpu::GpuContext::new() {
        Ok(context) => println!(
            "GPU: {} (software: {})",
            context.info(),
            context.info().software
        ),
        Err(error) => println!("no GPU: {error}"),
    }
}
