use anyhow::{Context, Result, anyhow, bail};
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use llama_cpp_2::{
    LlamaBackendDevice, LlamaBackendDeviceType, LogOptions, list_llama_ggml_backend_devices,
    send_logs_to_tracing,
};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::thread;

const LANE_TOKENS: usize = 2048;
const BATCH_TOKENS: usize = 2048;
const GPU_LANES: usize = 8;
const CPU_LANES: usize = 4;
const PENALTY_WINDOW: i32 = 64;

static BACKEND: LazyLock<Mutex<Option<LlamaBackend>>> = LazyLock::new(|| {
    send_logs_to_tracing(LogOptions::default().with_logs_enabled(false));
    Mutex::new(LlamaBackend::init().ok())
});

#[derive(Clone, Debug)]
pub struct Request {
    pub prompt: String,
    pub limit: usize,
    pub penalty: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub text: String,
    pub complete: bool,
}

pub trait Lanes {
    fn count(&self) -> usize;
    fn begin(&mut self, lane: usize, request: &Request) -> Result<()>;
    fn step(&mut self) -> Result<Vec<(usize, Answer)>>;
    fn partial(&self, lane: usize) -> String;
    fn produced(&self) -> usize;
}

struct Lane {
    sampler: LlamaSampler,
    waiting: Vec<LlamaToken>,
    sent: usize,
    sample_at: Option<i32>,
    bytes: Vec<u8>,
    left: usize,
}

struct Llama<'a> {
    model: &'a LlamaModel,
    context: LlamaContext<'a>,
    batch: LlamaBatch<'static>,
    lanes: Vec<Option<Lane>>,
    produced: usize,
}

fn readable(bytes: &[u8]) -> &str {
    match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default(),
    }
}

fn pick_gpu(devices: &[LlamaBackendDevice]) -> Option<&LlamaBackendDevice> {
    [
        LlamaBackendDeviceType::Gpu,
        LlamaBackendDeviceType::IntegratedGpu,
    ]
    .iter()
    .find_map(|kind| devices.iter().find(|device| device.device_type == *kind))
}

pub fn find_gpu() -> Result<Option<String>> {
    let backend = BACKEND.lock().unwrap_or_else(PoisonError::into_inner);
    backend.as_ref().context("cannot start llama.cpp")?;
    Ok(pick_gpu(&list_llama_ggml_backend_devices()).map(|gpu| gpu.description.clone()))
}

pub fn describe_device(gpu: Option<&str>) -> String {
    let gpu_build = cfg!(any(
        feature = "cuda",
        feature = "vulkan",
        all(target_os = "macos", target_arch = "aarch64")
    ));
    match gpu {
        Some(name) => format!("Using the GPU: {name}"),
        None if gpu_build => "No GPU found, using the CPU".to_string(),
        None => "Using the CPU, build with --features vulkan or cuda to use a GPU".to_string(),
    }
}

pub fn with_lanes<T>(
    path: &Path,
    lanes: Option<usize>,
    work: impl FnOnce(&mut dyn Lanes) -> Result<T>,
) -> Result<T> {
    let backend = BACKEND.lock().unwrap_or_else(PoisonError::into_inner);
    let backend = backend.as_ref().context("cannot start llama.cpp")?;
    let gpu = backend.supports_gpu_offload();
    let lanes = lanes.unwrap_or(if gpu { GPU_LANES } else { CPU_LANES });
    let model = LlamaModel::load_from_file(
        backend,
        path,
        &LlamaModelParams::default().with_n_gpu_layers(999),
    )
    .with_context(|| format!("cannot load {}", path.display()))?;
    let threads = thread::available_parallelism().map_or(4, usize::from);
    let threads = if gpu { threads / 2 } else { threads }.max(1) as i32;
    let params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new((LANE_TOKENS * lanes) as u32))
        .with_n_batch(BATCH_TOKENS as u32)
        .with_n_seq_max(lanes as u32)
        .with_n_threads(threads)
        .with_n_threads_batch(threads);
    let context = model
        .new_context(backend, params)
        .context("not enough memory, try a smaller --jobs")?;
    work(&mut Llama {
        model: &model,
        context,
        batch: LlamaBatch::new(BATCH_TOKENS, 1),
        lanes: (0..lanes).map(|_| None).collect(),
        produced: 0,
    })
}

impl Lanes for Llama<'_> {
    fn count(&self) -> usize {
        self.lanes.len()
    }

    fn produced(&self) -> usize {
        self.produced
    }

    fn begin(&mut self, lane: usize, request: &Request) -> Result<()> {
        let vocab = self.model.vocab();
        let waiting = vocab.tokenize(request.prompt.as_bytes(), vocab.should_add_bos(), true);
        if waiting.is_empty() || waiting.len() + request.limit > LANE_TOKENS {
            bail!("the passage is too long");
        }
        self.context
            .clear_kv_cache_seq(Some(lane as u32), None, None)?;
        self.lanes[lane] = Some(Lane {
            sampler: LlamaSampler::chain_simple([
                LlamaSampler::penalties(
                    vocab.n_tokens(),
                    PENALTY_WINDOW,
                    request.penalty,
                    0.0,
                    0.0,
                ),
                LlamaSampler::greedy(),
            ]),
            waiting,
            sent: 0,
            sample_at: None,
            bytes: Vec::new(),
            left: request.limit,
        });
        Ok(())
    }

    fn step(&mut self) -> Result<Vec<(usize, Answer)>> {
        self.batch.clear();
        let mut room = BATCH_TOKENS;
        let mut order: Vec<usize> = (0..self.lanes.len()).collect();
        order.sort_by_key(|at| {
            self.lanes[*at]
                .as_ref()
                .map_or(0, |lane| lane.waiting.len())
        });
        for at in order {
            let Some(lane) = &mut self.lanes[at] else {
                continue;
            };
            lane.sample_at = None;
            let count = lane.waiting.len().min(room);
            room -= count;
            let last = count == lane.waiting.len();
            for (offset, token) in lane.waiting.drain(..count).enumerate() {
                let wanted = last && offset + 1 == count;
                if wanted {
                    lane.sample_at = Some(self.batch.n_tokens());
                }
                self.batch
                    .add(token, lane.sent as i32, &[at as i32], wanted)?;
                lane.sent += 1;
            }
        }
        if self.batch.n_tokens() == 0 {
            return Ok(Vec::new());
        }
        self.context
            .decode(&mut self.batch)
            .map_err(|error| anyhow!("the model failed: {error}"))?;

        let vocab = self.model.vocab();
        let mut finished = Vec::new();
        for (at, slot) in self.lanes.iter_mut().enumerate() {
            let Some(lane) = slot else { continue };
            let Some(index) = lane.sample_at else {
                continue;
            };
            let token = lane.sampler.sample(&self.context, index);
            self.produced += 1;
            lane.left -= 1;
            let complete = vocab.is_eog(token);
            if !complete {
                lane.bytes.extend(vocab.token_to_piece(token, false, None));
            }
            if complete || lane.left == 0 {
                let text = String::from_utf8_lossy(&lane.bytes).trim().to_string();
                finished.push((at, Answer { text, complete }));
                *slot = None;
            } else {
                lane.waiting.push(token);
            }
        }
        Ok(finished)
    }

    fn partial(&self, lane: usize) -> String {
        self.lanes[lane]
            .as_ref()
            .map_or_else(String::new, |lane| readable(&lane.bytes).to_string())
    }
}

pub fn answer_all(lanes: &mut dyn Lanes, requests: &[Request]) -> Result<Vec<Answer>> {
    let mut answers = vec![Answer::default(); requests.len()];
    let mut running: Vec<Option<usize>> = vec![None; lanes.count()];
    let mut next = 0;
    loop {
        for (lane, job) in running.iter_mut().enumerate() {
            if job.is_none() && next < requests.len() {
                lanes.begin(lane, &requests[next])?;
                *job = Some(next);
                next += 1;
            }
        }
        if running.iter().all(Option::is_none) {
            return Ok(answers);
        }
        for (lane, answer) in lanes.step()? {
            if let Some(job) = running[lane].take() {
                answers[job] = answer;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, device_type: LlamaBackendDeviceType) -> LlamaBackendDevice {
        LlamaBackendDevice {
            index: 0,
            name: name.to_string(),
            description: name.to_string(),
            backend: "Vulkan".to_string(),
            memory_total: 0,
            memory_free: 0,
            device_type,
        }
    }

    #[test]
    fn holds_back_half_a_character() {
        let bytes = "café".as_bytes();
        assert_eq!(readable(&bytes[..4]), "caf");
        assert_eq!(readable(bytes), "café");
    }

    #[test]
    fn prefers_a_discrete_gpu_over_an_integrated_one() {
        let devices = [
            device("cpu", LlamaBackendDeviceType::Cpu),
            device("integrated", LlamaBackendDeviceType::IntegratedGpu),
            device("discrete", LlamaBackendDeviceType::Gpu),
        ];
        assert_eq!(pick_gpu(&devices).unwrap().name, "discrete");
        assert_eq!(pick_gpu(&devices[..2]).unwrap().name, "integrated");
        assert!(pick_gpu(&devices[..1]).is_none());
    }
}
