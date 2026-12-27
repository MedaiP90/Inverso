//! Choice between the CPU and the GPU for the pixel work.
//!
//! The CPU pipeline is the reference and is always available. The GPU is
//! used only if the user allows it and the device passes its self-test. Any
//! GPU failure gives a CPU result and a message, never a crash.

use std::sync::atomic::AtomicBool;

use inverso_core::{CameraImage, LinearImage};
use inverso_gpu::{GpuContext, GpuError};
use inverso_print::{FilmChain, FilmChainError, PrintError, Printer};
use serde::{Deserialize, Serialize};

/// The GPU processing setting of the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuMode {
    /// Always the CPU.
    Off,
    /// The GPU if a hardware GPU passes the self-test, else the CPU.
    #[default]
    Auto,
    /// The GPU; if it fails, the CPU and an error message.
    On,
}

impl GpuMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Auto, Self::On];
}

/// A message for the user about the GPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuNotice {
    /// Auto mode found no usable GPU: normal, only for information.
    Info(String),
    /// The GPU was asked for but failed.
    Error(String),
}

impl GpuNotice {
    pub fn text(&self) -> &str {
        match self {
            Self::Info(text) | Self::Error(text) => text,
        }
    }
}

/// Where the engine runs the pixel work.
#[derive(Clone, Debug, Default)]
pub enum Backend {
    #[default]
    Cpu,
    Gpu(GpuContext),
}

impl Backend {
    /// Chooses the backend for `mode`. Opening the GPU takes some time
    /// (up to about a second), so call this once and keep the result.
    pub fn select(mode: GpuMode) -> (Self, Option<GpuNotice>) {
        let (context, notice) = choose(mode, || {
            let context = GpuContext::new()?;
            // A software adapter runs on the CPU and is slower than the CPU pipeline.
            if mode == GpuMode::Auto && context.info().software {
                return Err(GpuError::Unsupported {
                    name: context.info().name.clone(),
                    reason: "it is a software adapter".to_owned(),
                });
            }
            Ok(context)
        });
        (context.map_or(Self::Cpu, Self::Gpu), notice)
    }

    /// The GPU context, `None` on the CPU.
    pub fn gpu(&self) -> Option<&GpuContext> {
        match self {
            Self::Cpu => None,
            Self::Gpu(context) => Some(context),
        }
    }

    /// The GPU for the film simulation of a digital print, `None` on the CPU.
    pub(crate) fn film_chain(&self) -> Option<&dyn FilmChain> {
        self.gpu().map(|context| context as &dyn FilmChain)
    }

    /// Runs `gpu` on `input` on the GPU backend. If it fails, or on the CPU
    /// backend, runs `cpu`, which takes `input`, so it needs no copy. A GPU
    /// failure also gives an error message for the user.
    pub fn run<I, T>(
        &self,
        input: I,
        gpu: impl FnOnce(&GpuContext, &I) -> Result<T, GpuError>,
        cpu: impl FnOnce(I) -> T,
    ) -> (T, Option<GpuNotice>) {
        fallback(self.gpu(), input, gpu, cpu)
    }
}

/// The mode logic, generic over the context so that tests can use a fake.
fn choose<C>(
    mode: GpuMode,
    create: impl FnOnce() -> Result<C, GpuError>,
) -> (Option<C>, Option<GpuNotice>) {
    if mode == GpuMode::Off {
        return (None, None);
    }
    match create() {
        Ok(context) => (Some(context), None),
        Err(error) if mode == GpuMode::Auto => {
            tracing::info!("no usable GPU, using the CPU: {error}");
            let text = format!("No usable GPU, the CPU processes the images: {error}.");
            (None, Some(GpuNotice::Info(text)))
        }
        Err(error) => {
            tracing::error!("GPU processing is on, but the GPU failed: {error}");
            let text = format!(
                "GPU processing is on, but the GPU failed: {error}. The CPU processes the images."
            );
            (None, Some(GpuNotice::Error(text)))
        }
    }
}

/// The per-operation fallback, generic over the context so that tests can
/// use a fake.
fn fallback<C, I, T>(
    context: Option<&C>,
    input: I,
    gpu: impl FnOnce(&C, &I) -> Result<T, GpuError>,
    cpu: impl FnOnce(I) -> T,
) -> (T, Option<GpuNotice>) {
    let Some(context) = context else {
        return (cpu(input), None);
    };
    match gpu(context, &input) {
        Ok(value) => (value, None),
        Err(error) => {
            let notice = operation_failed(&error);
            (cpu(input), Some(notice))
        }
    }
}

/// Logs `error` and gives the message for the user.
fn operation_failed(error: &GpuError) -> GpuNotice {
    tracing::warn!("GPU operation failed, using the CPU: {error}");
    GpuNotice::Error(format!(
        "The GPU failed, the CPU processed this step: {error}."
    ))
}

/// Prints `photo` on `chain`, or on the CPU without one. If `chain` gives no
/// picture, the CPU makes it. Only a failure gives a message: a photo that is too
/// large for the GPU is normal. `cancel` stops a print on `chain`.
pub(crate) fn print_photo(
    chain: Option<&dyn FilmChain>,
    printer: &Printer,
    photo: CameraImage,
    auto_exposure: f32,
    cancel: &AtomicBool,
) -> Result<(LinearImage, Option<GpuNotice>), PrintError> {
    let Some(chain) = chain else {
        return Ok((printer.print(photo, auto_exposure)?, None));
    };
    let (print, error) = printer.print_on(chain, photo, auto_exposure, cancel)?;
    let notice = match error {
        None | Some(FilmChainError::Cancelled) => None,
        Some(FilmChainError::TooLarge(reason)) => {
            tracing::info!("the photo is too large for the GPU, the CPU printed it: {reason}");
            None
        }
        Some(FilmChainError::Failed(reason)) => Some(operation_failed(&GpuError::Job(reason))),
    };
    Ok((print, notice))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed() -> Result<(), GpuError> {
        Err(GpuError::SelfTest("fake failure".to_owned()))
    }

    #[test]
    fn off_uses_the_cpu_without_trying_the_gpu() {
        let (context, notice) = choose(GpuMode::Off, || -> Result<(), GpuError> {
            panic!("Off must not open a GPU")
        });
        assert_eq!((context, notice), (None, None));
    }

    #[test]
    fn off_prints_digital_photos_on_the_cpu() {
        let (backend, notice) = Backend::select(GpuMode::Off);
        assert!(backend.film_chain().is_none());
        assert_eq!(notice, None);
    }

    #[test]
    fn auto_and_on_use_a_working_gpu_silently() {
        for mode in [GpuMode::Auto, GpuMode::On] {
            assert_eq!(choose(mode, || Ok(())), (Some(()), None), "{mode:?}");
        }
    }

    #[test]
    fn auto_falls_back_to_the_cpu_with_an_info_message() {
        let (context, notice) = choose(GpuMode::Auto, failed);
        assert_eq!(context, None);
        let Some(GpuNotice::Info(text)) = notice else {
            panic!("expected an info message, got {notice:?}");
        };
        assert!(text.contains("fake failure"), "{text}");
    }

    #[test]
    fn on_falls_back_to_the_cpu_with_an_error_message() {
        let (context, notice) = choose(GpuMode::On, failed);
        assert_eq!(context, None);
        assert!(matches!(notice, Some(GpuNotice::Error(_))), "{notice:?}");
    }

    #[test]
    fn a_failed_gpu_operation_gives_the_cpu_result_and_an_error() {
        let failed = |(): &(), _: &i32| Err(GpuError::SelfTest("x".into()));
        let (value, notice) = fallback(Some(&()), 7, failed, |input| input);
        assert_eq!(value, 7);
        assert!(matches!(notice, Some(GpuNotice::Error(_))));

        let doubled = |(): &(), input: &i32| Ok(input * 2);
        assert_eq!(fallback(Some(&()), 7, doubled, |input| input), (14, None));
        assert_eq!(fallback(None::<&()>, 7, doubled, |input| input), (7, None));
    }
}
