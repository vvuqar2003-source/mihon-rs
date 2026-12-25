//! ONNX Runtime session construction with hardware acceleration.
//!
//! The heavy convolutional models (detector, inpainting, OCR) run through ONNX
//! Runtime; everything else in the pipeline (line segmentation, masking, colour
//! fill, text rendering, translation HTTP) stays on the CPU. When a GPU
//! execution provider is available ORT splits each graph automatically: nodes
//! it supports run on the GPU, the rest fall back to the CPU provider.
//!
//! GPU support is compiled in through the `gpu` (WebGPU/D3D12/Vulkan, works on
//! any modern GPU) or `cuda` Cargo feature. If the provider cannot be
//! initialised the session transparently falls back to the CPU.

use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use std::sync::atomic::{AtomicBool, Ordering};

/// Which execution provider a session should prefer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Device {
    /// Try the GPU, fall back to CPU (default).
    Auto,
    /// Force CPU only.
    Cpu,
    /// Prefer the GPU, fall back to CPU.
    Gpu,
}

impl Default for Device {
    fn default() -> Self {
        Self::Auto
    }
}

impl Device {
    pub fn parse(s: &str) -> Device {
        match s.trim().to_ascii_lowercase().as_str() {
            "cpu" | "none" => Device::Cpu,
            "gpu" | "cuda" | "dml" | "directml" | "webgpu" => Device::Gpu,
            _ => Device::Auto,
        }
    }

    pub fn is_gpu(&self) -> bool {
        matches!(self, Device::Auto | Device::Gpu)
    }
}

static GPU_ACTIVE: AtomicBool = AtomicBool::new(false);

/// True once at least one session has actually been created on the GPU.
pub fn gpu_active() -> bool {
    GPU_ACTIVE.load(Ordering::Relaxed)
}

/// Number of CPU threads a session should use. When the GPU does the heavy
/// lifting we keep a few cores free for the CPU-side image work.
fn cpu_threads(gpu: bool) -> usize {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    if gpu {
        // DirectML/WebGPU do the heavy work; leave a couple of cores for the
        // CPU-side image ops and the UI, use the rest for CPU fallback nodes.
        cores.saturating_sub(2).clamp(4, 32)
    } else {
        cores.clamp(2, 32)
    }
}

fn base_builder(threads: usize) -> ort::Result<ort::session::builder::SessionBuilder> {
    Session::builder()?
        .with_optimization_level(GraphOptimizationLevel::Level3)?
        .with_intra_threads(threads)?
        .with_inter_threads(1)
}

fn commit_cpu(path: &str) -> ort::Result<Session> {
    use ort::execution_providers::CPUExecutionProvider;
    base_builder(cpu_threads(false))?
        .with_execution_providers([CPUExecutionProvider::default().build()])?
        .commit_from_file(path)
}

/// Try to build a session on the GPU. Returns `None` (and logs) if the
/// execution provider cannot be registered or the session cannot be created.
fn commit_gpu(path: &str) -> Option<Session> {
    #[cfg(not(any(feature = "gpu", feature = "cuda", feature = "dml")))]
    {
        let _ = path;
        None
    }
    #[cfg(any(feature = "gpu", feature = "cuda", feature = "dml"))]
    {
        use ort::execution_providers::{ExecutionProviderDispatch, CPUExecutionProvider};
        let providers: Vec<ExecutionProviderDispatch> = {
            #[allow(unused_mut)]
            let mut v: Vec<ExecutionProviderDispatch> = Vec::new();
            #[cfg(feature = "cuda")]
            {
                use ort::execution_providers::CUDAExecutionProvider;
                v.push(CUDAExecutionProvider::default().build());
            }
            #[cfg(all(feature = "dml", not(feature = "cuda"), target_os = "windows"))]
            {
                use ort::execution_providers::DirectMLExecutionProvider;
                v.push(DirectMLExecutionProvider::default().build());
            }
            #[cfg(all(feature = "gpu", not(feature = "cuda"), not(all(feature = "dml", target_os = "windows"))))]
            {
                use ort::execution_providers::WebGPUExecutionProvider;
                v.push(WebGPUExecutionProvider::default().with_enable_graph_capture(false).build());
            }
            v.push(CPUExecutionProvider::default().build());
            v
        };
        let builder = match base_builder(cpu_threads(true)) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("[accel] session options failed: {e}");
                return None;
            }
        };
        match builder.with_execution_providers(providers) {
            Ok(b) => match b.commit_from_file(path) {
                Ok(s) => {
                    GPU_ACTIVE.store(true, Ordering::Relaxed);
                    eprintln!("[accel] GPU session: {path}");
                    Some(s)
                }
                Err(e) => {
                    eprintln!("[accel] GPU session failed for {path} ({e}); using CPU");
                    None
                }
            },
            Err(e) => {
                eprintln!("[accel] GPU provider unavailable ({e}); using CPU");
                None
            }
        }
    }
}

/// Build an inference session for `path`, honouring the device preference and
/// always falling back to a working CPU session.
pub fn build_session(path: &str, device: Device) -> ort::Result<Session> {
    if device.is_gpu() {
        if let Some(s) = commit_gpu(path) {
            return Ok(s);
        }
    }
    commit_cpu(path)
}

/// Human readable label for the status bar / CLI.
pub fn backend_label(requested: Device) -> &'static str {
    if requested == Device::Cpu {
        "CPU"
    } else if gpu_active() {
        if cfg!(feature = "cuda") {
            "GPU (CUDA)"
        } else if cfg!(all(feature = "dml", target_os = "windows")) {
            "GPU (DirectML)"
        } else {
            "GPU (WebGPU)"
        }
    } else if cfg!(any(feature = "gpu", feature = "cuda", feature = "dml")) {
        "CPU (GPU bulunamadı)"
    } else {
        "CPU (GPU derlenmedi)"
    }
}

/// Writes a tiny Identity model that loads but has none of the inputs or output
/// shapes the pipeline expects, so running it fails.
#[cfg(test)]
pub(crate) fn unusable_model(name: &str) -> String {
    fn field(number: u8, body: &[u8]) -> Vec<u8> {
        [&[number << 3 | 2, body.len() as u8], body].concat()
    }
    let value = |name: &[u8]| [field(1, name), field(2, &field(1, &[1 << 3, 1]))].concat();
    let node = [field(1, b"x"), field(2, b"y"), field(4, b"Identity")].concat();
    let graph = [
        field(1, &node),
        field(2, b"g"),
        field(11, &value(b"x")),
        field(12, &value(b"y")),
    ]
    .concat();
    let model = [vec![1 << 3, 7], field(7, &graph), field(8, &[2 << 3, 13])].concat();
    let path = std::env::temp_dir().join(format!("mihon-{name}-{}.onnx", std::process::id()));
    std::fs::write(&path, model).unwrap();
    path.to_string_lossy().into_owned()
}
