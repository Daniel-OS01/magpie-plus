# Optional DirectML indexing on Windows x64

Magpie Plus defaults to CPU indexing. Windows users can enable a separate local DirectML worker for Multilingual E5 Base INT8 text passages and SigLIP 2 Base 224 INT8 image vectors. Each model can use a different device. Query text, OCR and FFmpeg video decoding retain their own paths. The video hardware decode switch does not control embedding.

## Setup

Use an x64 Python installation with compatible binary wheels. The commands below were tested with Python 3.14. Use a new virtual environment at the indicated location. The worker runs with Python isolated mode and its source is embedded in the application. This keeps the DirectML runtime separate from the desktop application's ONNX Runtime.

```powershell
$gpu = Join-Path $env:LOCALAPPDATA 'MagpiePlus-DirectML'
python -m venv $gpu
& "$gpu/Scripts/python.exe" -I -m pip install --only-binary=:all: onnxruntime-directml==1.24.4 numpy==2.5.1 tokenizers==0.22.2
```

Open Settings and find **Indexing threads**. The text and image device selectors appear above it when the corresponding Base INT8 model and an adapter are available. Choose **CPU** to turn off acceleration for either model. If a saved adapter disappears, select another device or CPU. Selections are local to this computer and are excluded from settings exports.

Each GPU worker receives passages or preprocessed pixels through private process pipes. Inference uses the cached model files. No model download or upload takes place in the worker. The app keeps the original CPU session for fallback. This uses more memory than CPU alone. Unsupported operators may run on the CPU. A worker failure, invalid response or 45-second batch timeout retries the work on CPU for the remainder of the model session. Changing the device reloads that model. Existing embeddings remain searchable.

Progress reports the last processor used, files per minute and approximate minutes left in the current pass. Large documents can take many batches, so estimates can change substantially. File counts do not measure passages per second.

## Compare devices

With a configured Windows build environment, point the benchmark at an existing cache containing both Base models and the staged CPU runtime. It reads model files and uses synthetic inputs without opening the index.

```powershell
$env:MAGPIE_TEST_MODEL_CACHE = Join-Path $env:APPDATA 'io.github.daniel-os01.magpie-plus/models'
$env:ORT_DYLIB_PATH = (Resolve-Path src-tauri/lib/windows-x64/onnxruntime.dll).Path
cargo run --locked --release -p magpie-core --features dynamic-ort --example windows_inference
```

The benchmark uses four CPU threads, a warm-up and nine timed batches per workload. It reports median throughput for Hebrew passages and generated images, four Hebrew retrieval checks and cosine similarity to CPU output. A missing-adapter test verifies CPU recovery. Rerun when the machine is otherwise idle. Results on personal files will vary with document length, image formats and background load.
