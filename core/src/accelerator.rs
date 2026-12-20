//! Optional, isolated DirectML sessions for the pinned Windows Base INT8 models.
//! Keep CPU sessions available for queries and for retrying failed batches.
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::Duration;

use anyhow::{ensure, Context, Result};

const DIM: usize = 768;
const SCRIPT: &str = include_str!("directml.py");

fn command() -> Result<Command> {
    let root = std::env::var_os("LOCALAPPDATA").context("missing LocalAppData")?;
    // Windows venv launchers start a second process. Own the interpreter
    // directly so a timeout terminates the process holding the GPU session.
    let venv = Path::new(&root).join("MagpiePlus-DirectML");
    let config = std::fs::read_to_string(venv.join("pyvenv.cfg"))?;
    let home = config
        .lines()
        .find_map(|line| line.strip_prefix("home = "))
        .context("DirectML Python home missing")?;
    ensure!(Path::new(home).is_absolute(), "invalid Python home");
    let mut cmd = Command::new(Path::new(home).join("python.exe"));
    cmd.args(["-I", "-S", "-u", "-c", SCRIPT])
        .arg(venv.join("Lib/site-packages"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    Ok(cmd)
}

pub fn devices() -> Result<Vec<String>> {
    if !cfg!(windows) {
        return Ok(Vec::new());
    }
    let output = command()?.arg("list").output()?;
    ensure!(output.status.success(), "DirectML device discovery failed");
    Ok(serde_json::from_slice(&output.stdout)?)
}

struct Request {
    data: Vec<u8>,
    rows: usize,
    reply: mpsc::Sender<Result<Vec<Vec<f32>>>>,
}

struct Worker {
    child: Child,
    send: mpsc::Sender<Request>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        #[cfg(not(windows))]
        let _ = self.child.wait();
    }
}

fn decode(bytes: &[u8]) -> Result<Vec<Vec<f32>>> {
    let (rows, tail) = bytes.as_chunks::<{ DIM * 4 }>();
    ensure!(
        tail.is_empty() && !rows.is_empty(),
        "invalid DirectML response size"
    );
    rows.iter()
        .map(|row| {
            let v: Vec<f32> = row
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            let norm: f32 = v.iter().map(|x| x * x).sum();
            ensure!((norm - 1.0).abs() < 0.001, "invalid DirectML vector");
            Ok(v)
        })
        .collect()
}

impl Worker {
    fn start(kind: &str, device: &str, path: &Path, threads: usize) -> Result<Self> {
        let mut child = command()?
            .args([kind, device])
            .arg(path)
            .arg(threads.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        let (send, requests) = mpsc::channel::<Request>();
        std::thread::spawn(move || {
            for req in requests {
                let result = (|| {
                    input.write_all(&u32::try_from(req.data.len())?.to_le_bytes())?;
                    input.write_all(&req.data)?;
                    input.flush()?;
                    let mut bytes = vec![0; req.rows * DIM * 4];
                    output.read_exact(&mut bytes)?;
                    decode(&bytes)
                })();
                if req.reply.send(result).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, send })
    }

    fn run(&self, data: Vec<u8>, rows: usize) -> Result<Vec<Vec<f32>>> {
        let (reply, receive) = mpsc::channel();
        self.send
            .send(Request { data, rows, reply })
            .map_err(|_| anyhow::anyhow!("worker stopped"))?;
        receive
            .recv_timeout(Duration::from_secs(45))
            .context("DirectML worker unavailable")?
    }
}

#[derive(Default)]
pub struct Accelerator {
    worker: Option<Worker>,
    device: String,
    active: Arc<AtomicBool>,
}

impl Accelerator {
    pub fn new(kind: &str, device: &str, path: &Path, threads: usize) -> Self {
        if device.is_empty() || !cfg!(windows) {
            return Self::default();
        }
        match Worker::start(kind, device, path, threads) {
            Ok(worker) => Self {
                worker: Some(worker),
                device: device.into(),
                active: Arc::default(),
            },
            Err(e) => {
                log::warn!("DirectML {kind} unavailable, using CPU: {e}");
                Self::default()
            }
        }
    }

    pub fn processor(&self) -> &str {
        if self.active.load(Ordering::Relaxed) {
            &self.device
        } else {
            "CPU"
        }
    }

    pub fn monitor(&self) -> impl Fn() -> String + use<> {
        let active = self.active.clone();
        let device = self.device.clone();
        move || {
            if active.load(Ordering::Relaxed) {
                device.clone()
            } else {
                "CPU".into()
            }
        }
    }

    pub fn available(&self) -> bool {
        self.worker.is_some()
    }

    pub fn run(&mut self, data: Vec<u8>, rows: usize) -> Option<Vec<Vec<f32>>> {
        match self.worker.as_ref()?.run(data, rows) {
            Ok(v) => {
                self.active.store(true, Ordering::Relaxed);
                Some(v)
            }
            Err(e) => {
                log::warn!("DirectML inference failed, retrying on CPU: {e:#}");
                self.active.store(false, Ordering::Relaxed);
                self.worker = None;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directml_rejects_invalid_embeddings() {
        assert!(decode(&[]).is_err());
        assert!(decode(&[0; 3]).is_err());
        let mut bytes = vec![0; DIM * 4];
        assert!(decode(&bytes).is_err());
        bytes[..4].copy_from_slice(&1.0f32.to_le_bytes());
        assert_eq!(decode(&bytes).unwrap()[0].len(), DIM);
        bytes[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }
}
